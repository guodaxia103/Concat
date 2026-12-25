// SPDX-License-Identifier: AGPL-3.0-or-later

//! Only resolve trusted, already installed local font packages. Draft URLs,
//! filenames and family names are never passed to the filesystem.
use std::path::{Path, PathBuf};

pub(super) fn roots() -> impl Iterator<Item = PathBuf> {
    let app = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let home = std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("AppData/Local"));
    super::archive()
        .map(|p| p.join("Materials/Fonts"))
        .into_iter()
        .chain(
            [app, home]
                .into_iter()
                .flatten()
                .filter(|p| p.is_absolute())
                .map(|p| p.join("Meitu/Kaipai/UserData/Cache/Materials/Fonts")),
        )
}

pub(super) fn children(dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .take(64)
        .filter(|e| e.file_type().is_ok_and(|t| !t.is_symlink()))
        .map(|e| e.path())
        .collect();
    paths.sort();
    paths
}

pub(super) fn resolve(id: &str) -> Option<(String, String)> {
    if id.is_empty() || id.len() > 20 || !id.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    for root in roots() {
        let Ok(base) = root.canonicalize() else {
            continue;
        };
        for package in children(&root.join(id)) {
            if !package.canonicalize().is_ok_and(|p| p.starts_with(&base)) {
                continue;
            }
            for path in children(&package) {
                let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
                    continue;
                };
                if !matches!(ext.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc")
                    || !path
                        .metadata()
                        .is_ok_and(|m| m.is_file() && m.len() <= 64 * 1024 * 1024)
                {
                    continue;
                }
                if let Some(family) = concat_text::families_in(&path).into_iter().next() {
                    return Some((family, path.to_str()?.to_owned()));
                }
            }
        }
    }
    None
}
