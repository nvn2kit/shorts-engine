//! Asset catalog stored in `manifest.json`.
//!
//! This file records imported media. Scene order, volumes, and subtitle style
//! stay in `project.json`. The manifest does not copy those settings.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::time::format_timestamp;

pub const PROJECT_FOLDERS: [&str; 6] = [
    "characters",
    "scenes",
    "audio",
    "subtitles",
    "thumbnails",
    "output",
];

/// Folders scanned for files that the manifest does not mention.
/// Rendered output is not an imported asset.
pub const ASSET_FOLDERS: [&str; 5] = ["characters", "scenes", "audio", "subtitles", "thumbnails"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetType {
    CharacterReference,
    SceneVideo,
    Voiceover,
    BackgroundMusic,
    SoundEffect,
    Subtitle,
    Thumbnail,
}

impl AssetType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CharacterReference => "character_reference",
            Self::SceneVideo => "scene_video",
            Self::Voiceover => "voiceover",
            Self::BackgroundMusic => "background_music",
            Self::SoundEffect => "sound_effect",
            Self::Subtitle => "subtitle",
            Self::Thumbnail => "thumbnail",
        }
    }

    pub fn folder(self) -> &'static str {
        match self {
            Self::CharacterReference => "characters",
            Self::SceneVideo => "scenes",
            Self::Voiceover | Self::BackgroundMusic | Self::SoundEffect => "audio",
            Self::Subtitle => "subtitles",
            Self::Thumbnail => "thumbnails",
        }
    }

    pub fn supports(self, format: &str) -> bool {
        let format = format.trim().trim_start_matches('.').to_ascii_lowercase();
        const VIDEO: &[&str] = &["mp4", "mov", "mkv", "webm"];
        const AUDIO: &[&str] = &["wav", "mp3", "m4a", "aac", "flac", "ogg"];
        const IMAGE: &[&str] = &["png", "jpg", "jpeg", "webp"];
        match self {
            Self::SceneVideo => VIDEO.contains(&format.as_str()),
            Self::Voiceover | Self::BackgroundMusic | Self::SoundEffect => {
                AUDIO.contains(&format.as_str())
            }
            Self::Subtitle => format == "srt",
            Self::CharacterReference | Self::Thumbnail => IMAGE.contains(&format.as_str()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetRecord {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: AssetType,
    /// Path relative to the project directory, with `/` separators.
    pub path: String,
    pub size: u64,
    pub format: String,
    pub imported_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub character_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CharacterRecord {
    pub id: String,
    pub name: String,
    /// Path relative to the project directory, with `/` separators.
    pub image: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetManifest {
    #[serde(default)]
    pub assets: Vec<AssetRecord>,
    #[serde(default)]
    pub characters: Vec<CharacterRecord>,
}

impl AssetManifest {
    pub fn empty() -> Self {
        Self {
            assets: Vec::new(),
            characters: Vec::new(),
        }
    }
}

pub fn manifest_path(project_dir: &Path) -> PathBuf {
    project_dir.join("manifest.json")
}

pub fn load_manifest_file(path: &Path) -> Result<AssetManifest> {
    let text =
        fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))?;
    parse_manifest(&text).map_err(|err| anyhow!("failed to parse {}: {err}", path.display()))
}

pub fn load_project_manifest(project_dir: &Path) -> Result<AssetManifest> {
    let path = manifest_path(project_dir);
    if !path.is_file() {
        bail!("manifest.json not found in {}", project_dir.display());
    }
    load_manifest_file(&path)
}

pub fn parse_manifest(json: &str) -> Result<AssetManifest> {
    let manifest: AssetManifest =
        serde_json::from_str(json).map_err(|err| anyhow!("invalid manifest.json: {err}"))?;
    validate_manifest(&manifest)?;
    Ok(manifest)
}

pub fn save_project_manifest(project_dir: &Path, manifest: &AssetManifest) -> Result<()> {
    validate_manifest(manifest)?;
    let bytes = manifest_bytes(manifest)?;
    publish_file(&manifest_path(project_dir), &bytes)
}

pub fn write_new_manifest(project_dir: &Path, manifest: &AssetManifest) -> Result<()> {
    validate_manifest(manifest)?;
    let bytes = manifest_bytes(manifest)?;
    write_new_file(&manifest_path(project_dir), &bytes)
}

pub(crate) fn manifest_bytes(manifest: &AssetManifest) -> Result<Vec<u8>> {
    let mut bytes =
        serde_json::to_vec_pretty(manifest).context("failed to encode manifest.json")?;
    bytes.push(b'\n');
    Ok(bytes)
}

pub(crate) fn write_new_file(path: &Path, bytes: &[u8]) -> Result<()> {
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

/// Replace `path` without deleting it until the new bytes are in place.
fn publish_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let temporary = path.with_extension("json.partial");
    fs::write(&temporary, bytes)
        .with_context(|| format!("failed to write {}", temporary.display()))?;
    match fs::rename(&temporary, path) {
        Ok(()) => Ok(()),
        Err(_) if path.exists() => {
            let backup = path.with_extension("json.bak");
            fs::rename(path, &backup).with_context(|| {
                let _ = fs::remove_file(&temporary);
                format!("failed to replace {}", path.display())
            })?;
            if let Err(rename_err) = fs::rename(&temporary, path) {
                let _ = fs::rename(&backup, path);
                let _ = fs::remove_file(&temporary);
                return Err(rename_err)
                    .with_context(|| format!("failed to publish {}", path.display()));
            }
            let _ = fs::remove_file(&backup);
            Ok(())
        }
        Err(err) => {
            let _ = fs::remove_file(&temporary);
            Err(err).with_context(|| format!("failed to publish {}", path.display()))
        }
    }
}

fn validate_manifest(manifest: &AssetManifest) -> Result<()> {
    let mut asset_ids = Vec::new();
    let mut paths = Vec::new();
    for asset in &manifest.assets {
        check_id("asset id", &asset.id)?;
        if asset_ids.contains(&asset.id) {
            bail!("duplicate asset id '{}'", asset.id);
        }
        asset_ids.push(asset.id.clone());
        let path = normalize_relative(&asset.path);
        if !is_safe_relative(&path) {
            bail!(
                "asset '{}' path escapes the project: {}",
                asset.id,
                asset.path
            );
        }
        if paths.contains(&path) {
            bail!("duplicate asset path '{path}'");
        }
        paths.push(path);
        if let Some(id) = &asset.character_id {
            check_id("character id", id)?;
        }
        if let Some(id) = &asset.scene_id {
            check_id("scene id", id)?;
        }
        check_optional_text("description", asset.description.as_deref())?;
    }
    let mut character_ids = Vec::new();
    for character in &manifest.characters {
        check_id("character id", &character.id)?;
        if character_ids.contains(&character.id) {
            bail!("duplicate character id '{}'", character.id);
        }
        character_ids.push(character.id.clone());
        check_label("character name", &character.name)?;
        if !is_safe_relative(&normalize_relative(&character.image)) {
            bail!(
                "character '{}' image escapes the project: {}",
                character.id,
                character.image
            );
        }
        check_optional_text("description", character.description.as_deref())?;
        check_optional_text("notes", character.notes.as_deref())?;
    }
    Ok(())
}

pub(crate) fn check_id(label: &str, id: &str) -> Result<()> {
    if id.is_empty() || id.len() > 128 {
        bail!("{label} must be 1 to 128 characters");
    }
    if !id
        .chars()
        .all(|c| c.is_alphanumeric() || c == '-' || c == '_' || c == '.')
    {
        bail!("{label} '{id}' contains unsupported characters");
    }
    if id.starts_with('.') || id == "." || id == ".." {
        bail!("{label} '{id}' is not allowed");
    }
    Ok(())
}

pub(crate) fn check_label(label: &str, value: &str) -> Result<()> {
    if value.trim().is_empty() || value.chars().any(char::is_control) {
        bail!("{label} must be a single non-empty line");
    }
    if value.trim().len() > 200 {
        bail!("{label} must be 200 characters or fewer");
    }
    Ok(())
}

pub(crate) fn check_optional_text(label: &str, value: Option<&str>) -> Result<()> {
    if let Some(value) = value {
        if value.chars().any(char::is_control) {
            bail!("{label} must be a single line");
        }
        if value.len() > 500 {
            bail!("{label} must be 500 characters or fewer");
        }
    }
    Ok(())
}

pub(crate) fn normalize_relative(path: &str) -> String {
    path.replace('\\', "/")
}

pub(crate) fn is_safe_relative(path: &str) -> bool {
    let normalized = normalize_relative(path);
    if normalized.is_empty() {
        return false;
    }
    let path = Path::new(&normalized);
    if path.is_absolute() {
        return false;
    }
    path.components()
        .all(|component| matches!(component, Component::Normal(_)))
}

pub(crate) fn file_format(path: &Path) -> String {
    path.extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

pub(crate) fn now_stamp() -> String {
    format_timestamp(std::time::SystemTime::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_an_empty_manifest_and_a_full_record() {
        let empty = parse_manifest(r#"{"assets":[],"characters":[]}"#).unwrap();
        assert!(empty.assets.is_empty());
        assert!(empty.characters.is_empty());

        let manifest = parse_manifest(
            r#"{
                "assets": [{
                    "id": "hook.video",
                    "type": "scene_video",
                    "path": "scenes/hook.mp4",
                    "size": 12,
                    "format": "mp4",
                    "imported_at": "2026-12-03T00:00:00.000Z",
                    "scene_id": "hook",
                    "description": "opening"
                }],
                "characters": [{
                    "id": "host",
                    "name": "Host",
                    "image": "characters/host.png"
                }]
            }"#,
        )
        .unwrap();
        assert_eq!(manifest.assets[0].kind, AssetType::SceneVideo);
        assert_eq!(manifest.assets[0].scene_id.as_deref(), Some("hook"));
        assert!(manifest.assets[0].character_id.is_none());
        assert_eq!(manifest.characters[0].name, "Host");
        assert!(manifest.characters[0].notes.is_none());
    }

    #[test]
    fn rejects_unknown_fields_duplicate_ids_and_escaping_paths() {
        let unknown = parse_manifest(r#"{"assets":[],"characters":[],"extra":true}"#).unwrap_err();
        assert!(unknown.to_string().contains("unknown field"), "{unknown}");

        let duplicate = parse_manifest(
            r#"{
                "assets": [
                    {"id":"a","type":"thumbnail","path":"thumbnails/a.png","size":1,"format":"png","imported_at":"t"},
                    {"id":"a","type":"thumbnail","path":"thumbnails/b.png","size":1,"format":"png","imported_at":"t"}
                ]
            }"#,
        )
        .unwrap_err();
        assert!(
            duplicate.to_string().contains("duplicate asset id"),
            "{duplicate}"
        );

        let escape = parse_manifest(
            r#"{
                "assets": [{
                    "id": "a",
                    "type": "scene_video",
                    "path": "scenes/../secret.mp4",
                    "size": 1,
                    "format": "mp4",
                    "imported_at": "t"
                }]
            }"#,
        )
        .unwrap_err();
        assert!(escape.to_string().contains("escapes"), "{escape}");
    }

    #[test]
    fn knows_supported_formats() {
        assert!(AssetType::SceneVideo.supports("MP4"));
        assert!(!AssetType::SceneVideo.supports("txt"));
        assert!(AssetType::Voiceover.supports("wav"));
        assert!(AssetType::Subtitle.supports("srt"));
        assert!(AssetType::CharacterReference.supports("png"));
        assert!(!AssetType::Thumbnail.supports("mp4"));
    }
}
