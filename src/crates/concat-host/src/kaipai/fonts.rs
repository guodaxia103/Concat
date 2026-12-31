// SPDX-License-Identifier: AGPL-3.0-or-later

//! Only resolve trusted, already installed local font packages. Draft URLs,
//! filenames and family names are never passed to the filesystem.
use std::{
    cmp::Reverse,
    path::{Path, PathBuf},
};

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

// Only interpret fully numeric versions. Real cache directories can also be
// opaque tokens, for which we retain the stable path ordering.
fn version(path: &Path) -> Option<[u64; 4]> {
    let name = path.file_name()?.to_str()?;
    let mut fields = [0; 4];
    for (i, part) in name
        .strip_prefix('v')
        .unwrap_or(name)
        .split('.')
        .enumerate()
    {
        if !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *fields.get_mut(i)? = part.parse().ok()?;
    }
    Some(fields)
}

fn candidates(dir: &Path, packages: bool) -> Vec<PathBuf> {
    const SCAN_LIMIT: usize = 512;
    const PROBE_LIMIT: usize = 64;
    let Ok(mut entries) = std::fs::read_dir(dir) else {
        return vec![];
    };
    let mut paths = Vec::new();
    for e in entries.by_ref().take(SCAN_LIMIT).flatten() {
        let Ok(kind) = e.file_type() else { continue };
        let path = e.path();
        let wanted = if packages {
            kind.is_dir()
        } else {
            kind.is_file()
                && path.extension().and_then(|s| s.to_str()).is_some_and(|s| {
                    matches!(s.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc")
                })
        };
        if wanted {
            paths.push(path);
        }
    }
    paths.sort_unstable();
    if packages {
        paths.sort_by_cached_key(|p| Reverse(version(p)));
    }
    if entries.next().is_some() || paths.len() > PROBE_LIMIT {
        log::warn!(
            "KaiPai local resource candidates truncated (scan {SCAN_LIMIT}, probe {PROBE_LIMIT})"
        );
        paths.truncate(PROBE_LIMIT);
    }
    paths
}

pub(super) fn packages(dir: &Path) -> Vec<PathBuf> {
    candidates(dir, true)
}

pub(super) fn resolve(id: &str) -> Option<(String, String)> {
    if id.is_empty() || id.len() > 20 || !id.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    for root in roots() {
        let Ok(base) = root.canonicalize() else {
            continue;
        };
        for package in packages(&root.join(id)) {
            if !package.canonicalize().is_ok_and(|p| p.starts_with(&base)) {
                continue;
            }
            for path in candidates(&package, false) {
                if !path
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_order_uses_numeric_versions_then_stable_opaque_names() {
        for names in [["v1.2", "v1.10", "z", "a"], ["a", "z", "v1.10", "v1.2"]] {
            let root = tempfile::tempdir().unwrap();
            for name in names {
                std::fs::create_dir(root.path().join(name)).unwrap();
            }
            assert_eq!(
                packages(root.path()),
                ["v1.10", "v1.2", "a", "z"].map(|name| root.path().join(name))
            );
        }
    }

    #[test]
    fn probe_limit_applies_after_version_selection() {
        let root = tempfile::tempdir().unwrap();
        for i in 0..65 {
            std::fs::create_dir(root.path().join(format!("{i:02}"))).unwrap();
        }
        let paths = packages(root.path());
        assert_eq!(paths.len(), 64);
        assert_eq!(paths[0], root.path().join("64"));
        assert_eq!(paths[63], root.path().join("01"));
    }
}
