// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Concat contributors

//! Pinned k2-fsa SenseVoiceSmall INT8 export. Keep weights out of projects.
use super::ID;
use crate::{DownloadProgress, transcribe::ModelStatus};
use concat_core::Halt;
use concat_host::AppDirs;
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};

struct KnownModel {
    id: &'static str,
    local: &'static str,
    upstream: &'static str,
    bytes: u64,
    sha256: &'static str,
}

const FILES: &[KnownModel] = &[
    KnownModel {
        id: "sensevoice-small-20240717-tokens.txt",
        local: "tokens.txt",
        upstream: "https://huggingface.co/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/2365baeacb507f821a0c8120fcee3d484dba7a07/tokens.txt",
        bytes: 315_894,
        sha256: "f449eb28dc567533d7fa59be34e2abca8784f771850c78a47fb731a31429a1dc",
    },
    KnownModel {
        id: "sensevoice-small-20240717-model.int8.onnx",
        local: "model.int8.onnx",
        upstream: "https://huggingface.co/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/2365baeacb507f821a0c8120fcee3d484dba7a07/model.int8.onnx",
        bytes: 239_233_841,
        sha256: "c71f0ce00bec95b07744e116345e33d8cbbe08cef896382cf907bf4b51a2cd51",
    },
];

pub(super) fn folder(dirs: &AppDirs) -> PathBuf {
    dirs.data.join("whisper-models").join(ID)
}

type Stamp = (std::time::SystemTime, Option<std::time::SystemTime>);

impl KnownModel {
    // None means a real file still needs its digest checked by a worker.
    fn checked(&self, dir: &std::path::Path, verify: bool) -> Option<bool> {
        static CHECKS: std::sync::Mutex<Vec<(PathBuf, Stamp, bool)>> =
            std::sync::Mutex::new(Vec::new());
        let path = dir.join(self.local);
        let stamp = || {
            let meta = fs::metadata(&path).ok()?;
            (meta.is_file() && meta.len() == self.bytes)
                .then_some((meta.modified().ok()?, meta.created().ok()))
        };
        let Some(before) = stamp() else {
            return Some(false);
        };
        let cache = || CHECKS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, _, valid)) = cache().iter().find(|(p, t, _)| p == &path && *t == before) {
            return Some(*valid);
        }
        if !verify {
            return None;
        }
        // Never hold the shared lock during a potentially large file read.
        let valid = concat_host::models::verify(&path, self.sha256).is_ok();
        if stamp() != Some(before) {
            return Some(false);
        }
        let mut checks = cache();
        checks.retain(|(p, _, _)| p != &path);
        checks.push((path, before, valid));
        Some(valid)
    }
}

pub(crate) fn status(dirs: &AppDirs, verify: bool) -> (ModelStatus, bool) {
    let dir = folder(dirs);
    let mut pending = false;
    let downloaded = FILES.iter().all(|file| match file.checked(&dir, verify) {
        Some(valid) => valid,
        None => {
            pending = true;
            false
        }
    });
    let model = ModelStatus {
        id: ID.into(),
        label: "SenseVoiceSmall".into(),
        blurb: "Chinese, English, Japanese, Korean and Cantonese. Local INT8 recognition.".into(),
        size_bytes: FILES.iter().map(|f| f.bytes).sum(),
        english_only: false,
        downloaded,
    };
    (model, pending)
}

pub(crate) fn sources(dirs: Option<&AppDirs>) -> Option<(String, Vec<String>)> {
    let dir = dirs.map(folder);
    let f = FILES.iter().find(|f| {
        dir.as_ref()
            .is_none_or(|d| f.checked(d, true) != Some(true))
    })?;
    Some((f.id.into(), concat_host::models::sources(f.id, f.upstream)))
}

pub(crate) fn download(
    dirs: &AppDirs,
    only: Option<&str>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(DownloadProgress),
) -> Result<(), Halt> {
    let dir = folder(dirs);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let requested = |file: &&KnownModel| only.is_none_or(|id| file.id == id);
    let total: u64 = FILES.iter().filter(requested).map(|file| file.bytes).sum();
    if total == 0 {
        return Err("unknown SenseVoice component".into());
    }
    let mut received = 0;
    for file in FILES.iter().filter(requested) {
        let path = dir.join(file.local);
        if file.checked(&dir, true) != Some(true) {
            let partial = dir.join(format!("{}.part", file.local));
            crate::fetch_model(
                file.id,
                file.upstream,
                &partial,
                ID,
                file.bytes,
                file.sha256,
                cancel,
                &mut |p| {
                    progress(DownloadProgress {
                        id: ID.into(),
                        received: received + p.received.min(file.bytes),
                        total,
                        unpacking: false,
                        done: false,
                    })
                },
            )?;
            concat_infer::forget(&dir);
            fs::rename(partial, path).map_err(|e| e.to_string())?;
        }
        received += file.bytes;
        if cancel.load(Ordering::Relaxed) {
            return Err(Halt::Cancelled);
        }
    }
    // Warm verification before notifying Settings, including a component
    // already present when the other one was supplied offline.
    let complete = status(dirs, true).0.downloaded;
    if !complete && only.is_none() {
        return Err("SenseVoice files changed during installation".into());
    }
    progress(DownloadProgress {
        id: ID.into(),
        received,
        total,
        unpacking: false,
        done: true,
    });
    Ok(())
}

pub(crate) fn delete(dirs: &AppDirs) -> Result<(), String> {
    let dir = folder(dirs);
    concat_infer::forget(&dir);
    for file in FILES {
        let path = dir.join(file.local);
        if path.is_file() {
            fs::remove_file(path).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_install_requests_the_first_invalid_component() {
        let root = std::env::temp_dir().join(format!("sv-install-{}", std::process::id()));
        let dirs = AppDirs::under(&root);
        let dir = folder(&dirs);
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(sources(Some(&dirs)).unwrap().0, FILES[0].id);
        fs::write(dir.join(FILES[0].local), vec![0; FILES[0].bytes as usize]).unwrap();
        assert!(status(&dirs, false).1);
        assert!(!status(&dirs, true).0.downloaded);
        assert!(!status(&dirs, false).1);
        assert_eq!(sources(Some(&dirs)).unwrap().0, FILES[0].id);
        fs::remove_dir_all(root).unwrap();
    }
}
