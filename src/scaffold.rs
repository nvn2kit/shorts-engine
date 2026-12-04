//! Create a project directory and a `project.json` the existing parser accepts.
//!
//! Templates name scene ids and the folders those files will occupy. They do
//! not create video, audio, or images.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde_json::json;

use crate::config;
use crate::manifest::{self, AssetManifest, PROJECT_FOLDERS};
use crate::validator::validate_project;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Template {
    Default,
    Horror,
    Funny,
    Survival,
}

impl Template {
    pub fn title(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Horror => "Horror & Mystery",
            Self::Funny => "Funny & Troll",
            Self::Survival => "Survival & Challenge",
        }
    }

    pub fn scenes(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Default => &[
                ("hook", "scenes/hook.mp4"),
                ("build", "scenes/build.mp4"),
                ("payoff", "scenes/payoff.mp4"),
            ],
            Self::Horror => &[
                ("hook", "scenes/hook.mp4"),
                ("clue", "scenes/clue.mp4"),
                ("reveal", "scenes/reveal.mp4"),
            ],
            Self::Funny => &[
                ("hook", "scenes/hook.mp4"),
                ("gag", "scenes/gag.mp4"),
                ("payoff", "scenes/payoff.mp4"),
            ],
            Self::Survival => &[
                ("setup", "scenes/setup.mp4"),
                ("attempt", "scenes/attempt.mp4"),
                ("result", "scenes/result.mp4"),
            ],
        }
    }
}

pub struct InitRequest<'a> {
    pub project_dir: &'a Path,
    pub name: &'a str,
    pub template: Template,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitReport {
    pub project_dir: PathBuf,
    pub name: String,
    pub template: Template,
    pub scene_ids: Vec<String>,
    pub missing_scene_files: Vec<String>,
}

pub fn format_init(report: &InitReport) -> String {
    let mut text = format!(
        "initialized project '{}'\n  directory: {}\n  template: {}\n  scenes: {}\n  manifest: manifest.json\n",
        report.name,
        report.project_dir.display(),
        report.template.title(),
        report.scene_ids.join(", ")
    );
    if report.missing_scene_files.is_empty() {
        text.push_str("  scene files: present\n");
    } else {
        text.push_str("  scene files not imported yet: ");
        text.push_str(&report.missing_scene_files.join(", "));
        text.push('\n');
    }
    text
}

/// Create the project. An existing `project.json` or `manifest.json` is left untouched.
pub fn init_project(request: &InitRequest<'_>) -> Result<InitReport> {
    let name = request.name.trim();
    if name.is_empty() || name.chars().any(char::is_control) {
        bail!("project name must be a single non-empty line");
    }
    if request.project_dir.is_file() {
        bail!(
            "project path is not a directory: {}",
            request.project_dir.display()
        );
    }

    let project_json = request.project_dir.join("project.json");
    let manifest_json = manifest::manifest_path(request.project_dir);
    if project_json.exists() {
        bail!("project already exists: {}", project_json.display());
    }
    if manifest_json.exists() {
        bail!("project already exists: {}", manifest_json.display());
    }
    for (id, file) in request.template.scenes() {
        let path = request.project_dir.join(file);
        if path.exists() && !path.is_file() {
            bail!("{} exists and is not a file", path.display());
        }
        manifest::check_id("scene id", id)?;
    }

    fs::create_dir_all(request.project_dir)
        .with_context(|| format!("failed to create {}", request.project_dir.display()))?;
    for folder in PROJECT_FOLDERS {
        fs::create_dir_all(request.project_dir.join(folder)).with_context(|| {
            format!(
                "failed to create {}",
                request.project_dir.join(folder).display()
            )
        })?;
    }

    let scenes = request
        .template
        .scenes()
        .iter()
        .map(|(id, file)| json!({ "id": id, "file": file }))
        .collect::<Vec<_>>();
    let mut project_bytes = serde_json::to_vec_pretty(&json!({
        "name": name,
        "scenes": scenes,
    }))
    .context("failed to encode project.json")?;
    project_bytes.push(b'\n');
    manifest::write_new_file(&project_json, &project_bytes)?;
    if let Err(err) = manifest::write_new_manifest(request.project_dir, &AssetManifest::empty()) {
        let _ = fs::remove_file(&project_json);
        return Err(err);
    }

    let config = config::load_project_file(&project_json)?;
    if config.name != name {
        bail!("generated project name was '{}'", config.name);
    }
    let scene_ids: Vec<String> = config
        .scenes
        .iter()
        .map(|scene| scene.id.clone().unwrap_or_default())
        .collect();
    if scene_ids.len() != request.template.scenes().len()
        || scene_ids.iter().any(|id| id.is_empty())
    {
        bail!("generated project did not keep the template scene ids");
    }

    let missing_scene_files = match validate_project(request.project_dir) {
        Ok(_) => Vec::new(),
        Err(err) => {
            let message = err.to_string();
            if !validation_is_only_missing_files(&message) {
                bail!("generated project failed validation:\n{message}");
            }
            request
                .template
                .scenes()
                .iter()
                .filter(|(_, file)| !request.project_dir.join(file).is_file())
                .map(|(_, file)| (*file).to_string())
                .collect()
        }
    };

    Ok(InitReport {
        project_dir: request.project_dir.to_path_buf(),
        name: name.to_string(),
        template: request.template,
        scene_ids,
        missing_scene_files,
    })
}

fn validation_is_only_missing_files(message: &str) -> bool {
    let mut saw_issue = false;
    for line in message.lines() {
        let line = line.trim();
        if line.is_empty() || line == "project validation failed:" {
            continue;
        }
        if line.starts_with("- ") && line.contains(" not found: ") {
            saw_issue = true;
            continue;
        }
        return false;
    }
    saw_issue
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    fn scratch(label: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        std::env::temp_dir().join(format!(
            "shorts-engine-init-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ))
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let path = scratch(label);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn initializes_each_template_and_validates_once_files_exist() {
        let cases = [
            (Template::Default, ["hook", "build", "payoff"]),
            (Template::Horror, ["hook", "clue", "reveal"]),
            (Template::Funny, ["hook", "gag", "payoff"]),
            (Template::Survival, ["setup", "attempt", "result"]),
        ];
        for (template, ids) in cases {
            let dir = TempDir::new(template.title());
            let report = init_project(&InitRequest {
                project_dir: &dir.0,
                name: "café \"night\"",
                template,
            })
            .unwrap();
            assert_eq!(report.scene_ids, ids);
            assert_eq!(report.missing_scene_files.len(), ids.len());
            for folder in PROJECT_FOLDERS {
                assert!(dir.0.join(folder).is_dir(), "{folder}");
            }
            let project = fs::read_to_string(dir.0.join("project.json")).unwrap();
            assert!(!project.contains("\"audio\""));
            assert!(!project.contains("\"subtitles\""));
            let parsed = config::load_project_file(&dir.0.join("project.json")).unwrap();
            assert_eq!(parsed.name, "café \"night\"");
            assert_eq!(parsed.scenes.len(), ids.len());
            manifest::load_project_manifest(&dir.0).unwrap();

            for file in template.scenes() {
                let path = dir.0.join(file.1);
                fs::write(&path, b"placeholder").unwrap();
            }
            let config = validate_project(&dir.0).unwrap();
            assert_eq!(config.scenes.len(), ids.len());
        }
    }

    #[test]
    fn does_not_overwrite_an_existing_project_or_scene_file() {
        let dir = TempDir::new("protect");
        let scene = dir.0.join("scenes/hook.mp4");
        fs::create_dir_all(scene.parent().unwrap()).unwrap();
        fs::write(&scene, b"keep-me").unwrap();
        fs::write(dir.0.join("notes.txt"), b"notes").unwrap();
        let report = init_project(&InitRequest {
            project_dir: &dir.0,
            name: "kept",
            template: Template::Horror,
        })
        .unwrap();
        assert!(
            report
                .missing_scene_files
                .iter()
                .all(|file| file != "scenes/hook.mp4")
        );
        assert_eq!(fs::read(&scene).unwrap(), b"keep-me");
        assert_eq!(fs::read(dir.0.join("notes.txt")).unwrap(), b"notes");
        let project = fs::read(dir.0.join("project.json")).unwrap();
        let manifest = fs::read(dir.0.join("manifest.json")).unwrap();

        let err = init_project(&InitRequest {
            project_dir: &dir.0,
            name: "other",
            template: Template::Funny,
        })
        .unwrap_err();
        assert!(err.to_string().contains("already exists"), "{err}");
        assert_eq!(fs::read(dir.0.join("project.json")).unwrap(), project);
        assert_eq!(fs::read(dir.0.join("manifest.json")).unwrap(), manifest);
        assert_eq!(fs::read(&scene).unwrap(), b"keep-me");
        let parsed = config::load_project_file(&dir.0.join("project.json")).unwrap();
        assert_eq!(parsed.name, "kept");
        assert_eq!(parsed.scenes[1].id.as_deref(), Some("clue"));
    }

    #[test]
    fn rejects_a_file_path_and_a_blank_name() {
        let dir = TempDir::new("file");
        let file = dir.0.join("not-a-dir");
        fs::write(&file, b"x").unwrap();
        let err = init_project(&InitRequest {
            project_dir: &file,
            name: "demo",
            template: Template::Default,
        })
        .unwrap_err();
        assert!(err.to_string().contains("not a directory"), "{err}");
        assert_eq!(fs::read(&file).unwrap(), b"x");

        let err = init_project(&InitRequest {
            project_dir: &dir.0.join("fresh"),
            name: "  ",
            template: Template::Default,
        })
        .unwrap_err();
        assert!(err.to_string().contains("name"), "{err}");
        assert!(!dir.0.join("fresh").exists());
    }
}
