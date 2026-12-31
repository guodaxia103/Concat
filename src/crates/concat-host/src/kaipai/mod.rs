// SPDX-License-Identifier: AGPL-3.0-or-later

//! Local KaiPai import. Source files and the original draft stay in place.
use crate::{ProjectInfo, Session, projects};
use concat_import::kaipai::{self, Plan};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufWriter, Read, Write},
    path::{Path, PathBuf},
};
mod fonts;
pub mod library;
pub mod manifest;
pub mod pack;
mod resources;
#[cfg(test)]
mod tests;
mod visuals;

/// Optional, private resource mirror beside this fork, never part of a project save.
pub fn archive() -> Option<PathBuf> {
    let base = std::env::var_os("CONCAT_KAIPAI_LIBRARY")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../.concat-local/kaipai")
        });
    if !base.join("inventory.json").is_file() {
        return None;
    }
    Some(
        base.canonicalize()
            .ok()?
            .to_string_lossy()
            .trim_start_matches(r"\\?\")
            .into(),
    )
}

/// Resolve an imported package to its offline copy, or a verified local original.
pub fn material(path: &str, folder: &str) -> Option<PathBuf> {
    if !matches!(folder, "Fonts" | "Packages") || path.starts_with(r"\\") || path.starts_with("//")
    {
        return None;
    }
    for fonts in fonts::roots() {
        let src = fonts.with_file_name(folder);
        let Ok(rel) = Path::new(path).strip_prefix(&src) else {
            continue;
        };
        if !rel
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            return None;
        }
        for target in self::fonts::roots() {
            let root = target.with_file_name(folder);
            let p = root.join(rel);
            if p.is_file()
                && p.canonicalize()
                    .ok()?
                    .starts_with(root.canonicalize().ok()?)
            {
                return Some(p);
            }
        }
    }
    None
}

fn source(path: &Path) -> PathBuf {
    if path.is_file()
        && matches!(
            path.file_name().and_then(|s| s.to_str()),
            Some("draft" | "draft.info")
        )
    {
        path.with_file_name("draft")
    } else {
        path.join("draft")
    }
}

/// Recognize a dropped draft or its folder. Content is checked by prepare.
pub fn is_draft(path: &Path) -> bool {
    source(path).is_file()
}

fn snapshot(path: &Path) -> Result<(Vec<u8>, String), String> {
    const LIMIT: u64 = kaipai::MAX_DRAFT_BYTES as u64;
    let mut bytes = Vec::new();
    let mut file = fs::File::open(path).map_err(io)?;
    let before = file.metadata().map_err(io)?;
    if !before.is_file() || before.len() > LIMIT {
        return Err("Expected a regular draft up to 64 MiB".into());
    }
    (&mut file)
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    let after = file.metadata().map_err(io)?;
    if before.len() != bytes.len() as u64
        || before.len() != after.len()
        || before.modified().ok() != after.modified().ok()
    {
        return Err("Draft is changing. Retry when KaiPai has saved.".into());
    }
    if bytes.len() as u64 > LIMIT {
        return Err("KaiPai draft exceeds 64 MiB".into());
    }
    let hash = format!("{:x}", Sha256::digest(&bytes));
    Ok((bytes, hash))
}

fn local(path: &str) -> bool {
    let p = Path::new(path);
    let normalized = path.replace('\\', "/");
    p.is_absolute()
        && !normalized.starts_with("//")
        && !normalized.contains("://")
        && !normalized.chars().skip(2).any(|c| c == ':')
        && matches!(
            p.extension()
                .and_then(|v| v.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase()
                .as_str(),
            "mov"
                | "mp4"
                | "m4v"
                | "mkv"
                | "webm"
                | "avi"
                | "mpg"
                | "mpeg"
                | "mxf"
                | "mts"
                | "m2ts"
                | "flv"
                | "wmv"
                | "mp3"
                | "wav"
                | "aac"
                | "m4a"
                | "flac"
                | "ogg"
                | "opus"
                | "wma"
                | "aif"
                | "aiff"
                | "png"
                | "jpg"
                | "jpeg"
                | "bmp"
                | "gif"
                | "webp"
                | "heic"
                | "tif"
                | "tiff"
                | "avif"
        )
}

/// An inspected draft. Consumed once when creating the new project.
pub struct Prepared {
    path: PathBuf,
    digest: String,
    plan: Plan,
}

impl Prepared {
    /// Includes unsupported features, file availability and source/item links.
    pub fn report(&self) -> &Value {
        &self.plan.report
    }

    /// Create and verify a separate native project before making it visible.
    pub fn publish(self, location: &str, name: Option<&str>) -> Result<ProjectInfo, String> {
        let parent = Path::new(location);
        if !parent.is_absolute() {
            return Err("Choose an absolute project location".into());
        }
        let draft = self
            .path
            .parent()
            .ok_or("No draft folder")?
            .canonicalize()
            .map_err(io)?;
        let ancestor = parent
            .ancestors()
            .find(|p| p.exists())
            .ok_or("Missing project location")?;
        if ancestor.canonicalize().map_err(io)?.starts_with(&draft) {
            return Err("Choose a folder outside the original draft".into());
        }
        fs::create_dir_all(parent).map_err(io)?;
        let base = projects::folder_name(name.unwrap_or(&self.plan.name));
        let base = base.trim_matches(['.', ' ']);
        let base = if base.is_empty() { "KaiPai" } else { base };
        let name = (1..=10000)
            .map(|i| {
                if i == 1 {
                    base.to_owned()
                } else {
                    format!("{base} ({i})")
                }
            })
            .find(|n| !parent.join(n).try_exists().unwrap_or(true))
            .ok_or("No free project name")?;
        let dest = parent.join(&name);
        let stage = parent.join(format!(
            ".kaipai-{}-{}",
            std::process::id(),
            &self.digest[..16]
        ));
        fs::create_dir(&stage).map_err(io)?;
        let result = (|| {
            let f = &self.plan.frame;
            let info = projects::create(
                stage.to_str().ok_or("Invalid project location")?,
                &name,
                f.width.get(),
                f.height.get(),
                i64::from(f.rate.num()),
                i64::from(f.rate.den()),
                [0, 0, 0, 255],
            )?;
            let root = Path::new(&info.path);
            let mut report = self.plan.report;
            let doc = &self.plan.document;
            {
                // Same native save path as save_document, with its read-back
                // check. Bind the report to the very bytes handed to save.
                let bytes = concat_doc::file::write(doc);
                concat_doc::save::save(&crate::session::document_path(root), bytes.as_bytes())
                    .map_err(|e| e.to_string())?;
                pack::bind_project(&mut report, doc, bytes.as_bytes())?;
            }
            match visuals::masks(root, &self.plan.document) {
                Ok(count) => report["portraitMasks"] = json!(count),
                Err(e) => {
                    log::warn!("Local portrait analysis incomplete: {e}");
                    if let Some(w) = report["warnings"].as_array_mut() {
                        w.push(json!("Portrait analysis incomplete; retry in editor"));
                    }
                }
            }
            {
                let file = fs::File::create(root.join("kaipai-import.json")).map_err(io)?;
                let mut writer = BufWriter::new(file);
                serde_json::to_writer_pretty(&mut writer, &report).map_err(|e| e.to_string())?;
                writer.flush().map_err(io)?;
            }
            drop(report);
            // Compare everything the native writer serializes, including the
            // ID counters omitted by Document::same_content.
            let reopened = Session::open_info(&info)?.document();
            if reopened.tables() != doc.tables() || reopened.mint() != doc.mint() {
                return Err("KaiPai project failed its save/reopen check".into());
            }
            drop(reopened);
            if snapshot(&self.path)?.1 != self.digest {
                return Err("Source draft changed during import".into());
            }
            if dest.try_exists().map_err(io)? {
                return Err("Destination already exists".into());
            }
            fs::rename(root, &dest).map_err(io)?;
            projects::open(dest.to_str().ok_or("Invalid destination")?)
        })();
        // Only the private directory created by this invocation is disposable.
        if let Err(e) = fs::remove_dir_all(&stage) {
            log::warn!("KaiPai staging cleanup failed: {e}");
        }
        result
    }
}
fn io(e: std::io::Error) -> String {
    e.to_string()
}

/// Inspect local references without creating a project or requesting any remote assets.
pub fn prepare(folder: &Path) -> Result<Prepared, String> {
    let path = source(folder);
    let (bytes, digest) = snapshot(&path)?;
    let root: Value =
        serde_json::from_slice(&bytes).map_err(|e| format!("Invalid KaiPai draft: {e}"))?;
    drop(bytes);
    let mut files = Vec::new();
    let mut plan = kaipai::plan_checked(
        &root,
        |s| {
            if !local(s) {
                return Err("Unsupported or non-local KaiPai media path".into());
            }
            let media = Path::new(s)
                .is_file()
                .then(|| crate::media::probe(s).ok())
                .flatten();
            files.push(json!({"name":Path::new(s).file_name().and_then(|n|n.to_str()),"online":media.is_some()}));
            Ok(media.map(|m| m.to_new_media()))
        },
        fonts::resolve,
        visuals::resolve,
        &mut resources::Local::default(),
    )?;
    plan.report["files"] = Value::Array(files);
    plan.report["sha256"] = json!(digest);
    plan.report["template"] = root["timeline"]["formulaModel"]["identifier"].clone();
    Ok(Prepared { path, digest, plan })
}
