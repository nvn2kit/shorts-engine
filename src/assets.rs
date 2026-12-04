//! Import, list, inspect, and check project assets.
//!
//! These commands read and copy files. They do not delete imported files,
//! overwrite a file that is already in the project, or reorder `project.json`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Component, Path};

use anyhow::{Context, Result, anyhow, bail};

use crate::config::{self, ProjectConfig};
use crate::ffmpeg::{self, FrameRate, RawProbe};
use crate::manifest::{
    ASSET_FOLDERS, AssetManifest, AssetRecord, AssetType, CharacterRecord, check_id, check_label,
    check_optional_text, file_format, is_safe_relative, load_project_manifest, manifest_path,
    normalize_relative, now_stamp, save_project_manifest,
};
use crate::sha256;
use crate::subtitles;

pub struct ImportRequest<'a> {
    pub project_dir: &'a Path,
    pub kind: AssetType,
    pub source: &'a Path,
    pub id: Option<&'a str>,
    pub scene_id: Option<&'a str>,
    pub character_id: Option<&'a str>,
    pub description: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedAsset {
    pub id: String,
    pub kind: AssetType,
    pub path: String,
    pub size: u64,
    pub copied: bool,
}

pub struct CharacterRequest<'a> {
    pub project_dir: &'a Path,
    pub id: &'a str,
    pub name: &'a str,
    pub image: &'a Path,
    pub description: Option<&'a str>,
    pub notes: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisteredCharacter {
    pub id: String,
    pub name: String,
    pub image: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedAsset {
    pub record: AssetRecord,
    pub missing: bool,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetList {
    pub assets: Vec<ListedAsset>,
    pub characters: Vec<CharacterRecord>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediaSummary {
    pub video_codec: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub frame_rate: Option<String>,
    pub audio_codec: Option<String>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
    pub duration_seconds: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InspectedAsset {
    pub record: AssetRecord,
    pub missing: bool,
    pub size: Option<u64>,
    pub unsupported: bool,
    pub media: Option<MediaSummary>,
    pub media_error: Option<String>,
    pub subtitle_cues: Option<usize>,
    pub subtitle_error: Option<String>,
    pub character_name: Option<String>,
    pub character_notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AssetInspection {
    pub assets: Vec<InspectedAsset>,
}

impl AssetInspection {
    pub fn has_problems(&self) -> bool {
        self.assets.iter().any(|asset| {
            asset.missing
                || asset.unsupported
                || asset.media_error.is_some()
                || asset.subtitle_error.is_some()
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateGroup {
    pub sha256: String,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyReport {
    pub manifest_missing: bool,
    pub missing_assets: Vec<String>,
    pub missing_project_files: Vec<String>,
    pub unreferenced: Vec<String>,
    pub untracked: Vec<String>,
    pub unsupported: Vec<String>,
    pub unreadable: Vec<String>,
    pub duplicates: Vec<DuplicateGroup>,
    pub scenes_without_assets: Vec<String>,
    pub missing_scenes: Vec<String>,
    pub unknown_scene_ids: Vec<String>,
    pub unknown_character_ids: Vec<String>,
}

impl VerifyReport {
    pub fn has_problems(&self) -> bool {
        self.manifest_missing
            || !self.missing_assets.is_empty()
            || !self.missing_project_files.is_empty()
            || !self.unreferenced.is_empty()
            || !self.untracked.is_empty()
            || !self.unsupported.is_empty()
            || !self.unreadable.is_empty()
            || !self.duplicates.is_empty()
            || !self.scenes_without_assets.is_empty()
            || !self.missing_scenes.is_empty()
            || !self.unknown_scene_ids.is_empty()
            || !self.unknown_character_ids.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SceneSlot {
    pub label: String,
    pub file: String,
    pub present: bool,
    pub size: Option<u64>,
    pub resolution: Option<(u32, u32)>,
    pub duration_seconds: Option<f64>,
    pub frame_rate: Option<String>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub probe_error: Option<String>,
    pub asset_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SceneMap {
    pub scenes: Vec<SceneSlot>,
    pub unknown_scene_ids: Vec<String>,
}

impl SceneMap {
    pub fn has_problems(&self) -> bool {
        !self.unknown_scene_ids.is_empty()
            || self.scenes.iter().any(|scene| {
                !scene.present || scene.asset_ids.is_empty() || scene.probe_error.is_some()
            })
    }
}

pub fn format_import(asset: &ImportedAsset) -> String {
    format!(
        "imported {}\n  type: {}\n  path: {}\n  size: {} bytes\n  copied: {}\n",
        asset.id,
        asset.kind.as_str(),
        asset.path,
        asset.size,
        if asset.copied { "yes" } else { "no" }
    )
}

pub fn format_character(character: &RegisteredCharacter) -> String {
    format!(
        "registered character {}\n  name: {}\n  image: {}\n",
        character.id, character.name, character.image
    )
}

pub fn import_asset(request: &ImportRequest<'_>) -> Result<ImportedAsset> {
    ensure_dir(request.project_dir)?;
    let mut manifest = load_project_manifest(request.project_dir)?;
    let description = clean_optional(request.description)?;
    let scene_id = clean_id("scene id", request.scene_id)?;
    let character_id = clean_id("character id", request.character_id)?;
    let (relative, copy) =
        planned_relative(request.project_dir, request.source, request.kind.folder())?;
    let id = match request.id {
        Some(id) => {
            let id = id.trim();
            check_id("asset id", id)?;
            id.to_string()
        }
        None => default_id(&file_name(request.source)?),
    };
    check_id("asset id", &id)?;
    if manifest.assets.iter().any(|asset| asset.id == id) {
        bail!("asset id '{id}' already exists");
    }
    if tracked_paths(&manifest).contains(&relative) {
        bail!("asset path already registered: {relative}");
    }
    if relative == "project.json" || relative == "manifest.json" {
        bail!("project files are not assets");
    }
    if copy {
        let dest = request.project_dir.join(&relative);
        if dest.exists() {
            bail!("asset already exists: {}", dest.display());
        }
        copy_exclusive(request.source, &dest)?;
    }
    let full = request.project_dir.join(&relative);
    let size = file_len(&full)?;
    let record = AssetRecord {
        id: id.clone(),
        kind: request.kind,
        path: relative.clone(),
        size,
        format: file_format(Path::new(&relative)),
        imported_at: now_stamp(),
        character_id,
        scene_id,
        description,
    };
    manifest.assets.push(record);
    save_project_manifest(request.project_dir, &manifest).with_context(|| {
        if copy {
            format!("{relative} was copied, but manifest.json was not updated")
        } else {
            "manifest.json was not updated".to_string()
        }
    })?;
    Ok(ImportedAsset {
        id,
        kind: request.kind,
        path: relative,
        size,
        copied: copy,
    })
}

pub fn register_character(request: &CharacterRequest<'_>) -> Result<RegisteredCharacter> {
    ensure_dir(request.project_dir)?;
    let mut manifest = load_project_manifest(request.project_dir)?;
    let id = request.id.trim();
    check_id("character id", id)?;
    let name = request.name.trim();
    check_label("character name", name)?;
    let description = clean_optional(request.description)?;
    let notes = clean_optional(request.notes)?;
    if manifest
        .characters
        .iter()
        .any(|character| character.id == id)
    {
        bail!("character id '{id}' already exists");
    }
    if manifest.assets.iter().any(|asset| asset.id == id) {
        bail!("asset id '{id}' already exists");
    }
    let (relative, copy) = planned_relative(
        request.project_dir,
        request.image,
        AssetType::CharacterReference.folder(),
    )?;
    if tracked_paths(&manifest).contains(&relative) {
        bail!("asset path already registered: {relative}");
    }
    if copy {
        let dest = request.project_dir.join(&relative);
        if dest.exists() {
            bail!("asset already exists: {}", dest.display());
        }
        copy_exclusive(request.image, &dest)?;
    }
    let size = file_len(&request.project_dir.join(&relative))?;
    manifest.characters.push(CharacterRecord {
        id: id.to_string(),
        name: name.to_string(),
        image: relative.clone(),
        description: description.clone(),
        notes,
    });
    manifest.assets.push(AssetRecord {
        id: id.to_string(),
        kind: AssetType::CharacterReference,
        path: relative.clone(),
        size,
        format: file_format(Path::new(&relative)),
        imported_at: now_stamp(),
        character_id: Some(id.to_string()),
        scene_id: None,
        description,
    });
    save_project_manifest(request.project_dir, &manifest).with_context(|| {
        if copy {
            format!("{relative} was copied, but manifest.json was not updated")
        } else {
            "manifest.json was not updated".to_string()
        }
    })?;
    Ok(RegisteredCharacter {
        id: id.to_string(),
        name: name.to_string(),
        image: relative,
    })
}

pub fn list_assets(project_dir: &Path) -> Result<AssetList> {
    ensure_dir(project_dir)?;
    let manifest = load_project_manifest(project_dir)?;
    let assets = manifest
        .assets
        .iter()
        .map(|record| {
            let full = project_dir.join(&record.path);
            let missing = !full.is_file();
            let size = if missing {
                record.size
            } else {
                file_len(&full).unwrap_or(record.size)
            };
            ListedAsset {
                record: record.clone(),
                missing,
                size,
            }
        })
        .collect();
    Ok(AssetList {
        assets,
        characters: manifest.characters,
    })
}

pub fn format_asset_list(list: &AssetList) -> String {
    let mut out = format!("assets ({})\n", list.assets.len());
    if list.assets.is_empty() {
        out.push_str("  none\n");
    }
    for asset in &list.assets {
        out.push_str(&format!(
            "  {}  {}  {}  {} bytes",
            asset.record.id,
            asset.record.kind.as_str(),
            asset.record.path,
            asset.size
        ));
        if asset.missing {
            out.push_str("  missing");
        }
        out.push('\n');
    }
    out.push_str(&format!("characters ({})\n", list.characters.len()));
    if list.characters.is_empty() {
        out.push_str("  none\n");
    }
    for character in &list.characters {
        out.push_str(&format!(
            "  {}  {}  {}\n",
            character.id, character.name, character.image
        ));
    }
    out
}

pub fn inspect_assets(project_dir: &Path) -> Result<AssetInspection> {
    ensure_dir(project_dir)?;
    let manifest = load_project_manifest(project_dir)?;
    let mut assets = Vec::with_capacity(manifest.assets.len());
    for record in &manifest.assets {
        assets.push(inspect_one(project_dir, record, &manifest.characters));
    }
    Ok(AssetInspection { assets })
}

pub fn format_asset_inspection(inspection: &AssetInspection) -> String {
    let mut out = String::new();
    if inspection.assets.is_empty() {
        out.push_str("no assets\n");
        return out;
    }
    for (index, asset) in inspection.assets.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        push(&mut out, &format!("asset {}", asset.record.id));
        push(&mut out, &format!("  type: {}", asset.record.kind.as_str()));
        push(&mut out, &format!("  path: {}", asset.record.path));
        match asset.size {
            Some(size) => push(&mut out, &format!("  size: {size} bytes")),
            None => push(&mut out, "  size: unknown"),
        }
        push(&mut out, &format!("  format: {}", asset.record.format));
        push(
            &mut out,
            &format!("  imported: {}", asset.record.imported_at),
        );
        if let Some(scene) = &asset.record.scene_id {
            push(&mut out, &format!("  scene: {scene}"));
        }
        if let Some(character) = &asset.record.character_id {
            match &asset.character_name {
                Some(name) => push(&mut out, &format!("  character: {character} ({name})")),
                None => push(&mut out, &format!("  character: {character}")),
            }
        }
        if let Some(notes) = &asset.character_notes {
            push(&mut out, &format!("  notes: {notes}"));
        }
        if let Some(description) = &asset.record.description {
            push(&mut out, &format!("  description: {description}"));
        }
        if asset.missing {
            push(&mut out, "  file: missing");
        }
        if asset.unsupported {
            push(
                &mut out,
                &format!(
                    "  unsupported: {} does not support '{}'",
                    asset.record.kind.as_str(),
                    asset.record.format
                ),
            );
        }
        if let Some(media) = &asset.media {
            push_media(&mut out, media);
        }
        if let Some(error) = &asset.media_error {
            push(&mut out, &format!("  media: {error}"));
        }
        if let Some(cues) = asset.subtitle_cues {
            push(&mut out, &format!("  subtitles: {cues} cues"));
        }
        if let Some(error) = &asset.subtitle_error {
            push(&mut out, &format!("  subtitles: {error}"));
        }
    }
    out
}

pub fn verify_assets(project_dir: &Path) -> Result<VerifyReport> {
    ensure_dir(project_dir)?;
    let project_json = project_dir.join("project.json");
    if !project_json.is_file() {
        bail!("project.json not found in {}", project_dir.display());
    }
    let config = config::load_project_file(&project_json)?;
    let manifest = if manifest_path(project_dir).is_file() {
        Some(load_project_manifest(project_dir)?)
    } else {
        None
    };
    build_verify(project_dir, &config, manifest.as_ref())
}

pub fn format_verify(report: &VerifyReport) -> String {
    let mut out = String::new();
    if report.manifest_missing {
        push(&mut out, "manifest: not found");
    } else {
        push(&mut out, "manifest: manifest.json");
    }
    section(&mut out, "missing assets", &report.missing_assets);
    section(
        &mut out,
        "missing project files",
        &report.missing_project_files,
    );
    section(&mut out, "unreferenced files", &report.unreferenced);
    section(&mut out, "untracked project files", &report.untracked);
    section(&mut out, "unsupported formats", &report.unsupported);
    section(&mut out, "unreadable files", &report.unreadable);
    if report.duplicates.is_empty() {
        push(&mut out, "duplicates: none");
    } else {
        push(&mut out, "duplicates:");
        for group in &report.duplicates {
            push(&mut out, &format!("  {}", group.sha256));
            for path in &group.paths {
                push(&mut out, &format!("    {path}"));
            }
        }
    }
    section(
        &mut out,
        "scenes without assets",
        &report.scenes_without_assets,
    );
    section(&mut out, "missing scenes", &report.missing_scenes);
    section(
        &mut out,
        "scene ids not in project.json",
        &report.unknown_scene_ids,
    );
    section(
        &mut out,
        "character ids not in the manifest",
        &report.unknown_character_ids,
    );
    out
}

/// Scene order is the order in `project.json`. This does not rewrite that file.
pub fn map_scenes(project_dir: &Path) -> Result<SceneMap> {
    ensure_dir(project_dir)?;
    let project_json = project_dir.join("project.json");
    if !project_json.is_file() {
        bail!("project.json not found in {}", project_dir.display());
    }
    let config = config::load_project_file(&project_json)?;
    let manifest = if manifest_path(project_dir).is_file() {
        load_project_manifest(project_dir)?
    } else {
        AssetManifest::empty()
    };
    let mut map = build_scene_map(project_dir, &config, &manifest);
    for scene in &mut map.scenes {
        if scene.present {
            probe_scene(project_dir, scene);
        }
    }
    Ok(map)
}

pub fn format_scene_map(map: &SceneMap) -> String {
    let mut out = String::new();
    for scene in &map.scenes {
        push(&mut out, &scene.label);
        push(&mut out, &format!("  file: {}", scene.file));
        if scene.present {
            push(&mut out, "  status: present");
            if let Some(size) = scene.size {
                push(&mut out, &format!("  size: {size} bytes"));
            }
            if let Some((width, height)) = scene.resolution {
                push(&mut out, &format!("  resolution: {width}x{height}"));
            }
            if let Some(duration) = scene.duration_seconds {
                push(&mut out, &format!("  duration: {duration:.3}s"));
            }
            if let Some(rate) = &scene.frame_rate {
                push(&mut out, &format!("  frame rate: {rate}"));
            }
            if let Some(codec) = &scene.video_codec {
                push(&mut out, &format!("  codec: {codec}"));
            }
            if let Some(codec) = &scene.audio_codec {
                push(&mut out, &format!("  audio: {codec}"));
            }
            if let Some(error) = &scene.probe_error {
                push(&mut out, &format!("  probe: {error}"));
            }
        } else {
            push(&mut out, "  status: missing");
        }
        if scene.asset_ids.is_empty() {
            push(&mut out, "  assets: none");
        } else {
            push(
                &mut out,
                &format!("  assets: {}", scene.asset_ids.join(", ")),
            );
        }
        out.push('\n');
    }
    let missing: Vec<String> = map
        .scenes
        .iter()
        .filter(|scene| !scene.present)
        .map(|scene| scene.label.clone())
        .collect();
    let unmapped: Vec<String> = map
        .scenes
        .iter()
        .filter(|scene| scene.asset_ids.is_empty())
        .map(|scene| scene.label.clone())
        .collect();
    section(&mut out, "missing scenes", &missing);
    section(&mut out, "scenes without assets", &unmapped);
    section(
        &mut out,
        "scene ids not in project.json",
        &map.unknown_scene_ids,
    );
    out
}

fn inspect_one(
    project_dir: &Path,
    record: &AssetRecord,
    characters: &[CharacterRecord],
) -> InspectedAsset {
    let full = project_dir.join(&record.path);
    let missing = !full.is_file();
    let size = if missing { None } else { file_len(&full).ok() };
    let unsupported = !record.kind.supports(&record.format);
    let character = record
        .character_id
        .as_ref()
        .and_then(|id| characters.iter().find(|character| character.id == *id));
    let (media, media_error) = if missing
        || !matches!(
            record.kind,
            AssetType::SceneVideo
                | AssetType::Voiceover
                | AssetType::BackgroundMusic
                | AssetType::SoundEffect
        ) {
        (None, None)
    } else {
        match ffmpeg::probe_raw(&full) {
            Ok(raw) => match summarize(record.kind, &raw) {
                Ok(summary) => (Some(summary), None),
                Err(err) => (None, Some(err)),
            },
            Err(err) => (None, Some(format!("{err:#}"))),
        }
    };
    let (subtitle_cues, subtitle_error) =
        if missing || record.kind != AssetType::Subtitle || unsupported {
            (None, None)
        } else {
            match fs::read_to_string(&full) {
                Ok(text) => match subtitles::parse_srt(&text) {
                    Ok(cues) => (Some(cues.len()), None),
                    Err(err) => (None, Some(err.to_string())),
                },
                Err(err) => (None, Some(err.to_string())),
            }
        };
    InspectedAsset {
        record: record.clone(),
        missing,
        size,
        unsupported,
        media,
        media_error,
        subtitle_cues,
        subtitle_error,
        character_name: character.map(|character| character.name.clone()),
        character_notes: character.and_then(|character| character.notes.clone()),
    }
}

fn summarize(kind: AssetType, raw: &RawProbe) -> Result<MediaSummary, String> {
    let video = raw
        .streams
        .iter()
        .find(|stream| stream.codec_type.as_deref() == Some("video") && !stream.attached_pic);
    let audio = raw
        .streams
        .iter()
        .find(|stream| stream.codec_type.as_deref() == Some("audio"));
    if kind == AssetType::SceneVideo && video.is_none() {
        return Err("no video stream".to_string());
    }
    if matches!(
        kind,
        AssetType::Voiceover | AssetType::BackgroundMusic | AssetType::SoundEffect
    ) && audio.is_none()
    {
        return Err("no audio stream".to_string());
    }
    Ok(MediaSummary {
        video_codec: video.and_then(|stream| stream.codec_name.clone()),
        width: video.and_then(|stream| stream.width),
        height: video.and_then(|stream| stream.height),
        frame_rate: video.and_then(|stream| stream.frame_rate).map(format_fps),
        audio_codec: audio.and_then(|stream| stream.codec_name.clone()),
        sample_rate: audio.and_then(|stream| stream.sample_rate),
        channels: audio.and_then(|stream| stream.channels),
        duration_seconds: raw
            .duration_seconds
            .or_else(|| video.and_then(|stream| stream.duration_seconds))
            .or_else(|| audio.and_then(|stream| stream.duration_seconds)),
    })
}

fn build_verify(
    project_dir: &Path,
    config: &ProjectConfig,
    manifest: Option<&AssetManifest>,
) -> Result<VerifyReport> {
    let empty = AssetManifest::empty();
    let manifest_ref = manifest.unwrap_or(&empty);
    let tracked = tracked_paths(manifest_ref);
    let scanned = scan_asset_files(project_dir)?;
    let mut unreferenced = Vec::new();
    for path in &scanned {
        if !tracked.contains(path) {
            unreferenced.push(path.clone());
        }
    }

    let mut missing_assets = Vec::new();
    let mut unsupported = Vec::new();
    for asset in &manifest_ref.assets {
        let path = normalize_relative(&asset.path);
        if !project_dir.join(&path).is_file() {
            missing_assets.push(format!("{}: {path}", asset.id));
        }
        if !asset.kind.supports(&asset.format) {
            unsupported.push(format!(
                "{}: {} does not support '{}'",
                asset.id,
                asset.kind.as_str(),
                asset.format
            ));
        }
    }
    for character in &manifest_ref.characters {
        let image = normalize_relative(&character.image);
        if !project_dir.join(&image).is_file() {
            missing_assets.push(format!("character {}: {image}", character.id));
        }
        if !tracked.contains(&image) {
            missing_assets.push(format!(
                "character {} image is not registered as an asset: {image}",
                character.id
            ));
        }
    }

    let mut missing_project_files = Vec::new();
    let mut untracked = Vec::new();
    for (label, path) in project_media(config) {
        if !is_safe_relative(&path) {
            missing_project_files.push(format!("{label}: path escapes the project ({path})"));
            continue;
        }
        if !project_dir.join(&path).is_file() {
            missing_project_files.push(format!("{label}: {path}"));
        } else if !tracked.contains(&path) && !unreferenced.iter().any(|item| item == &path) {
            untracked.push(format!("{label}: {path}"));
        }
    }

    let character_ids: BTreeSet<&str> = manifest_ref
        .characters
        .iter()
        .map(|character| character.id.as_str())
        .collect();
    let mut unknown_character_ids = Vec::new();
    for asset in &manifest_ref.assets {
        if let Some(id) = &asset.character_id
            && !character_ids.contains(id.as_str())
        {
            unknown_character_ids.push(format!("{} -> {id}", asset.id));
        }
    }

    let scene_map = build_scene_map(project_dir, config, manifest_ref);
    let scenes_without_assets = scene_map
        .scenes
        .iter()
        .filter(|scene| scene.asset_ids.is_empty())
        .map(|scene| scene.label.clone())
        .collect();
    let missing_scenes = scene_map
        .scenes
        .iter()
        .filter(|scene| !scene.present)
        .map(|scene| scene.label.clone())
        .collect();

    let mut to_hash = tracked
        .iter()
        .filter(|path| project_dir.join(path).is_file())
        .cloned()
        .collect::<BTreeSet<_>>();
    for path in &unreferenced {
        if project_dir.join(path).is_file() {
            to_hash.insert(path.clone());
        }
    }
    let mut hashed: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut unreadable = Vec::new();
    for path in to_hash {
        match sha256::hash_file(&project_dir.join(&path)) {
            Ok(hash) => {
                hashed.entry(hash).or_default().insert(path);
            }
            Err(err) => unreadable.push(format!("{path}: {err:#}")),
        }
    }
    let duplicates = hashed
        .into_iter()
        .filter(|(_, paths)| paths.len() > 1)
        .map(|(sha256, paths)| DuplicateGroup {
            sha256,
            paths: paths.into_iter().collect(),
        })
        .collect();

    Ok(VerifyReport {
        manifest_missing: manifest.is_none(),
        missing_assets,
        missing_project_files,
        unreferenced,
        untracked,
        unsupported,
        unreadable,
        duplicates,
        scenes_without_assets,
        missing_scenes,
        unknown_scene_ids: scene_map.unknown_scene_ids,
        unknown_character_ids,
    })
}

fn build_scene_map(
    project_dir: &Path,
    config: &ProjectConfig,
    manifest: &AssetManifest,
) -> SceneMap {
    let scene_ids: BTreeSet<String> = config
        .scenes
        .iter()
        .filter_map(|scene| {
            scene
                .id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(ToOwned::to_owned)
        })
        .collect();
    let mut scenes = Vec::with_capacity(config.scenes.len());
    for (index, scene) in config.scenes.iter().enumerate() {
        let file = portable(&scene.file);
        let id = scene
            .id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty());
        let label = match id {
            Some(id) => format!("scene {} ({id})", index + 1),
            None => format!("scene {}", index + 1),
        };
        let mut asset_ids = Vec::new();
        for asset in &manifest.assets {
            let path_match = normalize_relative(&asset.path) == file;
            let id_match = match (&asset.scene_id, id) {
                (Some(asset_id), Some(scene_id)) => asset_id == scene_id,
                _ => false,
            };
            if path_match || id_match {
                asset_ids.push(asset.id.clone());
            }
        }
        let full = project_dir.join(&file);
        let present = is_safe_relative(&file) && full.is_file();
        let mut slot = SceneSlot {
            label,
            file,
            present,
            size: None,
            resolution: None,
            duration_seconds: None,
            frame_rate: None,
            video_codec: None,
            audio_codec: None,
            probe_error: None,
            asset_ids,
        };
        if present {
            slot.size = file_len(&full).ok();
        }
        scenes.push(slot);
    }
    let unknown_scene_ids = manifest
        .assets
        .iter()
        .filter_map(|asset| {
            asset.scene_id.as_ref().and_then(|id| {
                if scene_ids.contains(id) {
                    None
                } else {
                    Some(format!("{} -> {id}", asset.id))
                }
            })
        })
        .collect();
    SceneMap {
        scenes,
        unknown_scene_ids,
    }
}

fn probe_scene(project_dir: &Path, scene: &mut SceneSlot) {
    let full = project_dir.join(&scene.file);
    if !AssetType::SceneVideo.supports(&file_format(&full)) {
        scene.probe_error = Some(format!("unsupported scene format '{}'", file_format(&full)));
        return;
    }
    match ffmpeg::probe_raw(&full) {
        Ok(raw) => match summarize(AssetType::SceneVideo, &raw) {
            Ok(media) => {
                scene.resolution = match (media.width, media.height) {
                    (Some(width), Some(height)) => Some((width, height)),
                    _ => None,
                };
                scene.duration_seconds = media.duration_seconds;
                scene.frame_rate = media.frame_rate;
                scene.video_codec = media.video_codec;
                scene.audio_codec = media.audio_codec;
            }
            Err(err) => scene.probe_error = Some(err),
        },
        Err(err) => scene.probe_error = Some(format!("{err:#}")),
    }
}

fn project_media(config: &ProjectConfig) -> Vec<(String, String)> {
    let mut files = Vec::new();
    for (index, scene) in config.scenes.iter().enumerate() {
        let label = match scene.id.as_deref().map(str::trim) {
            Some(id) if !id.is_empty() => format!("scene {} ({id})", index + 1),
            _ => format!("scene {}", index + 1),
        };
        files.push((label, portable(&scene.file)));
    }
    if let Some(audio) = &config.audio {
        if let Some(path) = &audio.voiceover {
            files.push(("voiceover".to_string(), portable(path)));
        }
        if let Some(path) = &audio.music {
            files.push(("music".to_string(), portable(path)));
        }
        for (index, effect) in audio.effects.iter().enumerate() {
            files.push((
                format!("sound effect {}", index + 1),
                portable(&effect.file),
            ));
        }
    }
    if let Some(subtitles) = &config.subtitles {
        files.push(("subtitles".to_string(), portable(&subtitles.file)));
    }
    files
}

fn planned_relative(project: &Path, source: &Path, folder: &str) -> Result<(String, bool)> {
    if !source.is_file() {
        bail!("asset file not found: {}", source.display());
    }
    let name = file_name(source)?;
    if path_inside(project, source)? {
        return Ok((relative_from_project(project, source)?, false));
    }
    let relative = format!("{folder}/{name}");
    if !is_safe_relative(&relative) {
        bail!("asset path escapes the project: {relative}");
    }
    Ok((relative, true))
}

fn path_inside(project: &Path, file: &Path) -> Result<bool> {
    let project = project
        .canonicalize()
        .with_context(|| format!("failed to resolve {}", project.display()))?;
    let file = file
        .canonicalize()
        .with_context(|| format!("failed to resolve {}", file.display()))?;
    Ok(file.starts_with(project))
}

fn relative_from_project(project: &Path, file: &Path) -> Result<String> {
    let project = project.canonicalize()?;
    let file = file.canonicalize()?;
    let relative = file
        .strip_prefix(&project)
        .map_err(|_| anyhow!("file is outside the project: {}", file.display()))?;
    let mut parts = Vec::new();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            bail!("file is outside the project: {}", file.display());
        };
        let text = part
            .to_str()
            .ok_or_else(|| anyhow!("asset path is not valid Unicode: {}", file.display()))?;
        parts.push(text);
    }
    let text = parts.join("/");
    if !is_safe_relative(&text) {
        bail!("file is outside the project: {}", file.display());
    }
    Ok(text)
}

fn file_name(path: &Path) -> Result<String> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| anyhow!("asset file name is not valid Unicode: {}", path.display()))?;
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\\') {
        bail!("asset file name is not usable: {name}");
    }
    Ok(name.to_string())
}

fn default_id(file_name: &str) -> String {
    let stem = Path::new(file_name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("asset");
    let mut id = String::new();
    for c in stem.chars() {
        if c.is_alphanumeric() || c == '-' || c == '_' || c == '.' {
            id.push(c);
        } else if c.is_whitespace() && !id.ends_with('_') {
            id.push('_');
        }
    }
    let id = id.trim_matches(|c| c == '_' || c == '.').to_string();
    if id.is_empty() {
        "asset".to_string()
    } else {
        id.chars().take(128).collect()
    }
}

fn clean_id(label: &str, value: Option<&str>) -> Result<Option<String>> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    check_id(label, value)?;
    Ok(Some(value.to_string()))
}

fn clean_optional(value: Option<&str>) -> Result<Option<String>> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    check_optional_text("text", Some(value))?;
    Ok(Some(value.to_string()))
}

fn tracked_paths(manifest: &AssetManifest) -> BTreeSet<String> {
    let mut paths = BTreeSet::new();
    for asset in &manifest.assets {
        paths.insert(normalize_relative(&asset.path));
    }
    for character in &manifest.characters {
        paths.insert(normalize_relative(&character.image));
    }
    paths
}

fn scan_asset_files(project_dir: &Path) -> Result<Vec<String>> {
    let mut found = Vec::new();
    for folder in ASSET_FOLDERS {
        walk(&project_dir.join(folder), project_dir, &mut found)?;
    }
    found.sort();
    found.dedup();
    Ok(found)
}

fn walk(dir: &Path, root: &Path, found: &mut Vec<String>) -> Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    let mut entries = fs::read_dir(dir)
        .with_context(|| format!("failed to read {}", dir.display()))?
        .collect::<Result<Vec<_>, _>>()
        .with_context(|| format!("failed to read {}", dir.display()))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name();
        let text = name.to_string_lossy();
        if text.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let file_type = entry
            .file_type()
            .with_context(|| format!("failed to read {}", path.display()))?;
        if file_type.is_symlink() {
            if path.is_file() {
                found.push(relative_display(root, &path));
            }
            continue;
        }
        if file_type.is_dir() {
            walk(&path, root, found)?;
        } else if file_type.is_file() {
            found.push(relative_display(root, &path));
        }
    }
    Ok(())
}

fn relative_display(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    relative
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn copy_exclusive(source: &Path, dest: &Path) -> Result<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let mut input =
        File::open(source).with_context(|| format!("failed to read {}", source.display()))?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dest)
        .with_context(|| format!("failed to create {}", dest.display()))?;
    if let Err(err) = io::copy(&mut input, &mut output) {
        drop(output);
        let _ = fs::remove_file(dest);
        return Err(err).with_context(|| format!("failed to copy {}", dest.display()));
    }
    Ok(())
}

fn file_len(path: &Path) -> Result<u64> {
    Ok(fs::metadata(path)
        .with_context(|| format!("failed to read {}", path.display()))?
        .len())
}

fn portable(path: &Path) -> String {
    normalize_relative(&path.to_string_lossy())
}

fn ensure_dir(project_dir: &Path) -> Result<()> {
    if !project_dir.exists() {
        bail!("project directory not found: {}", project_dir.display());
    }
    if !project_dir.is_dir() {
        bail!("project path is not a directory: {}", project_dir.display());
    }
    Ok(())
}

fn format_fps(rate: FrameRate) -> String {
    if rate.denominator != 0 && rate.numerator.is_multiple_of(rate.denominator) {
        format!("{}", rate.numerator / rate.denominator)
    } else {
        format!("{:.2}", rate.as_fps())
    }
}

fn push(out: &mut String, line: &str) {
    out.push_str(line);
    out.push('\n');
}

fn push_media(out: &mut String, media: &MediaSummary) {
    if let (Some(width), Some(height)) = (media.width, media.height) {
        push(out, &format!("  resolution: {width}x{height}"));
    }
    if let Some(codec) = &media.video_codec {
        push(out, &format!("  video codec: {codec}"));
    }
    if let Some(rate) = &media.frame_rate {
        push(out, &format!("  frame rate: {rate}"));
    }
    if let Some(codec) = &media.audio_codec {
        push(out, &format!("  audio codec: {codec}"));
    }
    if let Some(rate) = media.sample_rate {
        push(out, &format!("  sample rate: {rate}"));
    }
    if let Some(channels) = media.channels {
        push(out, &format!("  channels: {channels}"));
    }
    if let Some(duration) = media.duration_seconds {
        push(out, &format!("  duration: {duration:.3}s"));
    }
}

fn section(out: &mut String, title: &str, items: &[String]) {
    if items.is_empty() {
        push(out, &format!("{title}: none"));
        return;
    }
    push(out, &format!("{title}:"));
    for item in items {
        push(out, &format!("  {item}"));
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::scaffold::{InitRequest, Template, init_project};
    use crate::validator::validate_project;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "shorts-engine-assets-{label}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn init(dir: &Path) {
        init_project(&InitRequest {
            project_dir: dir,
            name: "demo",
            template: Template::Horror,
        })
        .unwrap();
    }

    fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
        let mut files = Vec::new();
        for name in ["project.json", "manifest.json", "notes.txt"] {
            let path = dir.join(name);
            if path.is_file() {
                files.push((name.to_string(), fs::read(path).unwrap()));
            }
        }
        files
    }

    #[test]
    fn imports_unicode_and_special_names_without_overwriting() {
        let project = TempDir::new("names");
        init(&project.0);
        let project_bytes = fs::read(project.0.join("project.json")).unwrap();
        let outside = TempDir::new("outside");
        let source = outside.0.join("café clip #1.mp4");
        fs::write(&source, b"video-bytes").unwrap();
        let voice = outside.0.join("voice over (take 1).wav");
        fs::write(&voice, b"voice-bytes").unwrap();

        let blocked = project.0.join("scenes/café clip #1.mp4");
        fs::write(&blocked, b"original").unwrap();
        let err = import_asset(&ImportRequest {
            project_dir: &project.0,
            kind: AssetType::SceneVideo,
            source: &source,
            id: None,
            scene_id: Some("hook"),
            character_id: None,
            description: Some("opening"),
        })
        .unwrap_err();
        assert!(err.to_string().contains("already exists"), "{err}");
        assert_eq!(fs::read(&blocked).unwrap(), b"original");
        fs::remove_file(&blocked).unwrap();

        let imported = import_asset(&ImportRequest {
            project_dir: &project.0,
            kind: AssetType::SceneVideo,
            source: &source,
            id: None,
            scene_id: Some("hook"),
            character_id: None,
            description: Some("opening"),
        })
        .unwrap();
        assert_eq!(imported.path, "scenes/café clip #1.mp4");
        assert_eq!(imported.id, "café_clip_1");
        assert!(imported.copied);
        assert_eq!(
            fs::read(project.0.join(&imported.path)).unwrap(),
            b"video-bytes"
        );
        assert_eq!(fs::read(&source).unwrap(), b"video-bytes");

        let voice_asset = import_asset(&ImportRequest {
            project_dir: &project.0,
            kind: AssetType::Voiceover,
            source: &voice,
            id: None,
            scene_id: None,
            character_id: None,
            description: None,
        })
        .unwrap();
        assert_eq!(voice_asset.path, "audio/voice over (take 1).wav");
        assert_eq!(
            fs::read(project.0.join(&voice_asset.path)).unwrap(),
            b"voice-bytes"
        );
        assert_eq!(
            fs::read(project.0.join("project.json")).unwrap(),
            project_bytes
        );

        let manifest = load_project_manifest(&project.0).unwrap();
        assert_eq!(manifest.assets[0].scene_id.as_deref(), Some("hook"));
        assert_eq!(manifest.assets[0].description.as_deref(), Some("opening"));
        assert!(manifest.assets[1].scene_id.is_none());
    }

    #[test]
    fn registers_a_character_without_replacing_the_image() {
        let project = TempDir::new("character");
        init(&project.0);
        let project_bytes = fs::read(project.0.join("project.json")).unwrap();
        let outside = TempDir::new("portrait");
        let image = outside.0.join("host ref.png");
        fs::write(&image, b"png-bytes").unwrap();
        let registered = register_character(&CharacterRequest {
            project_dir: &project.0,
            id: "host",
            name: "The Host",
            image: &image,
            description: Some("front view"),
            notes: Some("manual reference only"),
        })
        .unwrap();
        assert_eq!(registered.image, "characters/host ref.png");
        assert_eq!(
            fs::read(project.0.join(&registered.image)).unwrap(),
            b"png-bytes"
        );
        let err = register_character(&CharacterRequest {
            project_dir: &project.0,
            id: "host",
            name: "Other",
            image: &image,
            description: None,
            notes: None,
        })
        .unwrap_err();
        assert!(err.to_string().contains("already exists"), "{err}");
        assert_eq!(
            fs::read(project.0.join(&registered.image)).unwrap(),
            b"png-bytes"
        );
        assert_eq!(
            fs::read(project.0.join("project.json")).unwrap(),
            project_bytes
        );
        let manifest = load_project_manifest(&project.0).unwrap();
        assert_eq!(
            manifest.characters[0].notes.as_deref(),
            Some("manual reference only")
        );
        assert_eq!(manifest.assets[0].kind, AssetType::CharacterReference);
    }

    #[test]
    fn reports_missing_unreferenced_and_duplicate_files_without_writing() {
        let project = TempDir::new("verify");
        init(&project.0);
        let outside = TempDir::new("dupes");
        let first = outside.0.join("take-a.mp4");
        let second = outside.0.join("take-b.mp4");
        fs::write(&first, b"same-bytes").unwrap();
        fs::write(&second, b"same-bytes").unwrap();
        import_asset(&ImportRequest {
            project_dir: &project.0,
            kind: AssetType::SceneVideo,
            source: &first,
            id: Some("take_a"),
            scene_id: None,
            character_id: Some("nobody"),
            description: None,
        })
        .unwrap();
        import_asset(&ImportRequest {
            project_dir: &project.0,
            kind: AssetType::SceneVideo,
            source: &second,
            id: Some("take_b"),
            scene_id: Some("not_in_project"),
            character_id: None,
            description: None,
        })
        .unwrap();
        fs::write(project.0.join("scenes/loose.mp4"), b"loose").unwrap();
        fs::write(project.0.join("scenes/.hidden"), b"skip").unwrap();
        fs::create_dir_all(project.0.join("output")).unwrap();
        fs::write(project.0.join("output/done.mp4"), b"same-bytes").unwrap();
        fs::write(project.0.join("notes.txt"), b"txt").unwrap();
        let bad = outside.0.join("notes.txt");
        fs::write(&bad, b"notes").unwrap();
        import_asset(&ImportRequest {
            project_dir: &project.0,
            kind: AssetType::SceneVideo,
            source: &bad,
            id: Some("notes"),
            scene_id: None,
            character_id: None,
            description: None,
        })
        .unwrap();
        fs::remove_file(project.0.join("scenes/take-a.mp4")).unwrap();

        let before = snapshot(&project.0);
        let loose = fs::read(project.0.join("scenes/loose.mp4")).unwrap();
        let report = verify_assets(&project.0).unwrap();
        let text = format_verify(&report);
        assert!(report.has_problems());
        assert!(text.contains("take_a: scenes/take-a.mp4"), "{text}");
        assert!(text.contains("scenes/loose.mp4"), "{text}");
        assert!(!text.contains(".hidden"), "{text}");
        assert!(!text.contains("output/done.mp4"), "{text}");
        assert!(
            text.contains("notes: scene_video does not support 'txt'"),
            "{text}"
        );
        assert!(text.contains("take_a -> nobody"), "{text}");
        assert!(text.contains("take_b -> not_in_project"), "{text}");
        assert!(text.contains("scene 1 (hook)"), "{text}");
        assert!(
            report.duplicates.iter().all(|group| {
                group
                    .paths
                    .iter()
                    .all(|path| !path.contains("take-b") && path != "output/done.mp4")
            }),
            "a missing twin is not reported as a duplicate"
        );
        assert_eq!(snapshot(&project.0), before);
        assert_eq!(fs::read(project.0.join("scenes/loose.mp4")).unwrap(), loose);
        assert_eq!(fs::read(project.0.join("notes.txt")).unwrap(), b"txt");

        fs::write(project.0.join("scenes/take-a.mp4"), b"same-bytes").unwrap();
        let report = verify_assets(&project.0).unwrap();
        let group = report
            .duplicates
            .iter()
            .find(|group| {
                group.paths.iter().any(|path| path.ends_with("take-a.mp4"))
                    && group.paths.iter().any(|path| path.ends_with("take-b.mp4"))
            })
            .expect("duplicate pair");
        assert_eq!(group.sha256.len(), 64);
        assert!(!group.paths.iter().any(|path| path.ends_with("loose.mp4")));
    }

    #[test]
    fn keeps_project_scene_order_while_mapping_assets() {
        let project = TempDir::new("scenes");
        init(&project.0);
        let project_bytes = fs::read(project.0.join("project.json")).unwrap();
        let outside = TempDir::new("clips");
        fs::write(outside.0.join("reveal.mp4"), b"reveal").unwrap();
        fs::write(outside.0.join("other.mp4"), b"other").unwrap();
        import_asset(&ImportRequest {
            project_dir: &project.0,
            kind: AssetType::SceneVideo,
            source: &outside.0.join("other.mp4"),
            id: Some("other_video"),
            scene_id: Some("other"),
            character_id: None,
            description: None,
        })
        .unwrap();
        import_asset(&ImportRequest {
            project_dir: &project.0,
            kind: AssetType::SceneVideo,
            source: &outside.0.join("reveal.mp4"),
            id: Some("reveal_video"),
            scene_id: Some("reveal"),
            character_id: None,
            description: None,
        })
        .unwrap();
        let map = map_scenes(&project.0).unwrap();
        let labels: Vec<_> = map
            .scenes
            .iter()
            .map(|scene| scene.label.as_str())
            .collect();
        assert_eq!(
            labels,
            ["scene 1 (hook)", "scene 2 (clue)", "scene 3 (reveal)"]
        );
        assert!(!map.scenes[0].present);
        assert!(map.scenes[0].asset_ids.is_empty());
        assert_eq!(map.scenes[2].asset_ids, ["reveal_video"]);
        assert!(map.scenes[2].present);
        assert_eq!(map.unknown_scene_ids, ["other_video -> other"]);
        assert_eq!(
            fs::read(project.0.join("project.json")).unwrap(),
            project_bytes
        );
        let parsed = config::load_project_file(&project.0.join("project.json")).unwrap();
        assert_eq!(
            parsed
                .scenes
                .iter()
                .map(|scene| scene.id.as_deref().unwrap())
                .collect::<Vec<_>>(),
            ["hook", "clue", "reveal"]
        );
    }

    #[test]
    fn leaves_an_old_project_without_a_manifest_unchanged() {
        let project = TempDir::new("legacy");
        fs::create_dir_all(project.0.join("scenes")).unwrap();
        fs::write(project.0.join("scenes/a.mp4"), b"legacy").unwrap();
        let json = r#"{
            "name": "legacy",
            "scenes": [{ "file": "scenes/a.mp4" }],
            "audio": { "voiceover": "audio/voice.wav" }
        }"#;
        fs::write(project.0.join("project.json"), json).unwrap();
        let bytes = fs::read(project.0.join("project.json")).unwrap();
        let err = validate_project(&project.0).unwrap_err();
        assert!(err.to_string().contains("voiceover"), "{err}");
        fs::create_dir_all(project.0.join("audio")).unwrap();
        fs::write(project.0.join("audio/voice.wav"), b"voice").unwrap();
        assert_eq!(validate_project(&project.0).unwrap().name, "legacy");

        let report = verify_assets(&project.0).unwrap();
        assert!(report.manifest_missing);
        assert!(
            report
                .unreferenced
                .iter()
                .any(|path| path == "scenes/a.mp4")
        );
        assert!(
            report
                .scenes_without_assets
                .iter()
                .any(|label| label == "scene 1")
        );
        assert!(!manifest_path(&project.0).exists());
        assert_eq!(fs::read(project.0.join("project.json")).unwrap(), bytes);
        assert_eq!(fs::read(project.0.join("scenes/a.mp4")).unwrap(), b"legacy");
        assert!(list_assets(&project.0).is_err());
    }
}
