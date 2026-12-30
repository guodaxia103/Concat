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

pub(crate) fn status(dirs: &AppDirs) -> ModelStatus {
    let dir = folder(dirs);
    ModelStatus {
        id: ID.into(),
        label: "SenseVoiceSmall".into(),
        blurb: "Chinese, English, Japanese, Korean and Cantonese. Local INT8 recognition.".into(),
        size_bytes: FILES.iter().map(|f| f.bytes).sum(),
        english_only: false,
        downloaded: FILES
            .iter()
            .all(|f| fs::metadata(dir.join(f.local)).is_ok_and(|m| m.len() == f.bytes)),
    }
}

pub(crate) fn sources() -> (String, Vec<String>) {
    let f = &FILES[1];
    (f.id.into(), concat_host::models::sources(f.id, f.upstream))
}

pub(crate) fn download(
    dirs: &AppDirs,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(DownloadProgress),
) -> Result<(), Halt> {
    let dir = folder(dirs);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let total = status(dirs).size_bytes;
    let mut received = 0;
    for file in FILES {
        let path = dir.join(file.local);
        if !fs::metadata(&path).is_ok_and(|m| m.len() == file.bytes) {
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
            fs::rename(partial, path).map_err(|e| e.to_string())?;
        }
        received += file.bytes;
        if cancel.load(Ordering::Relaxed) {
            return Err(Halt::Cancelled);
        }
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
