// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Concat contributors

//! SenseVoiceSmall on the editor's existing CPU ONNX runtime. Keep pauses in the
//! recording: a speech detector may mistake restarts under music for silence.
mod background;
mod features;
mod model;
mod timing;

use crate::{
    JobStage,
    transcribe::Segment,
    words::{Layout, captions},
};
use concat_core::Halt;
use concat_host::AppDirs;
use concat_infer::{
    Options,
    ort::{self, value::Tensor},
};
pub(crate) use model::{delete, download, sources, status};
use std::sync::atomic::{AtomicBool, Ordering};

/// The installed model and transcription cache identity.
pub use crate::SENSEVOICE_ID as ID;
pub use background::{Background, background_kind, steady_background};
const RATE: usize = 16000;

/// Languages covered by the pinned export, including automatic detection.
pub fn supports(language: Option<&str>) -> bool {
    language_id(language).is_some()
}

fn language_id(language: Option<&str>) -> Option<i32> {
    match language {
        None | Some("" | "auto") => Some(0),
        Some("zh") => Some(3),
        Some("en") => Some(4),
        Some("yue") => Some(7),
        Some("ja") => Some(11),
        Some("ko") => Some(12),
        _ => None,
    }
}

struct Emission {
    piece: String,
    time: f64,
    confidence: f32,
}

fn decode(logits: &[f32], vocab: &[String]) -> Vec<Emission> {
    let mut previous = 0;
    let mut out = Vec::new();
    // The export prepends language, emotion, audio event and text normalization.
    for (t, row) in logits.chunks_exact(vocab.len()).skip(4).enumerate() {
        let mut id = 0;
        for (i, &v) in row.iter().enumerate() {
            if v > row[id] {
                id = i;
            }
        }
        let piece = &vocab[id];
        if id != 0 && id != previous && !piece.starts_with('<') {
            let denom = row.iter().map(|x| (*x - row[id]).exp()).sum::<f32>();
            out.push(Emission {
                piece: piece.clone(),
                time: t as f64 * 0.06,
                confidence: 1. / denom.max(1.),
            });
        }
        previous = id;
    }
    out
}

fn window(pcm: &[f32]) -> usize {
    // Bound attention and logits memory. Prefer a quiet 40 ms seam.
    let max = 72 * RATE;
    if pcm.len() <= max {
        return pcm.len();
    }
    let from = max - 10 * RATE;
    let step = RATE / 50;
    (from..=max - step)
        .step_by(step)
        .min_by(|&a, &b| {
            let energy = |i: usize| pcm[i - step..i + step].iter().map(|x| x * x).sum::<f32>();
            energy(a).total_cmp(&energy(b))
        })
        .unwrap_or(max)
}

pub(crate) fn transcribe(
    dirs: &AppDirs,
    pcm: &[f32],
    language: Option<&str>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(JobStage),
) -> Result<Vec<Segment>, Halt> {
    if pcm.is_empty() {
        return Err("nothing to transcribe: the clip has no audio".into());
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(Halt::Cancelled);
    }
    let lang = language_id(language).ok_or("SenseVoiceSmall: choose Whisper for this language")?;
    let dir = model::folder(dirs);
    if !status(dirs).downloaded {
        return Err("SenseVoiceSmall is not installed. See Settings > Transcriber.".into());
    }
    let text = std::fs::read_to_string(dir.join("tokens.txt")).map_err(|e| e.to_string())?;
    let mut vocab = Vec::new();
    for line in text.lines() {
        let Some((token, id)) = line.rsplit_once(' ') else {
            return Err("invalid SenseVoice vocabulary".into());
        };
        if id.parse::<usize>() != Ok(vocab.len()) {
            return Err("invalid SenseVoice token order".into());
        }
        vocab.push(token.to_owned());
    }
    let shared = concat_infer::cached(
        &dir.join("model.int8.onnx"),
        Options::cpu(concat_infer::threads().min(4)),
        &mut || progress(JobStage::Loading),
    )?;
    let mut net = shared
        .lock()
        .map_err(|_| "SenseVoice session unavailable".to_owned())?;
    let (mean, scale) = {
        let meta = net.session().metadata().map_err(|e| e.to_string())?;
        let read = |k: &str| {
            meta.custom(k)
                .unwrap_or_default()
                .split(',')
                .map(|x| x.parse::<f32>())
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())
        };
        if meta.custom("model_type").as_deref() != Some("sense_voice_ctc") || vocab.len() != 25055 {
            return Err("incompatible SenseVoiceSmall export".into());
        }
        (read("neg_mean")?, read("inv_stddev")?)
    };
    let mut words = Vec::new();
    let mut at = 0;
    while pcm.len() - at >= 400 {
        if cancel.load(Ordering::Relaxed) {
            return Err(Halt::Cancelled);
        }
        let end = at + window(&pcm[at..]);
        let audio = &pcm[at..end];
        progress(JobStage::Working {
            done: at as f32 / pcm.len() as f32,
            next: end as f32 / pcm.len() as f32,
        });
        if audio.iter().any(|x| x.abs() > 1e-5) {
            let x = features::extract(audio, &mean, &scale)?;
            let n = x.len() / features::WIDTH;
            let emitted = net.run(|session| {
                let fail = |e: ort::Error| format!("SenseVoice: {e}");
                let input =
                    ort::value::TensorRef::from_array_view(([1, n, features::WIDTH], x.as_slice()))
                        .map_err(fail)?;
                let scalar = |a: i32| Tensor::from_array(([1usize], vec![a])).map_err(fail);
                let output = session
                    .run(ort::inputs![
                        input,
                        scalar(n as i32)?,
                        scalar(lang)?,
                        scalar(14)?
                    ])
                    .map_err(fail)?;
                let (shape, data) = output["logits"].try_extract_tensor::<f32>().map_err(fail)?;
                if shape.len() != 3 || shape[2] != vocab.len() as i64 {
                    return Err("invalid SenseVoice logits".into());
                }
                Ok(decode(data, &vocab))
            })?;
            if cancel.load(Ordering::Relaxed) {
                return Err(Halt::Cancelled);
            }
            words.extend(timing::words(emitted, audio, at as f64 / RATE as f64));
        }
        at = end;
    }
    Ok(captions(&words, Layout::default()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn automatic_and_explicit_languages_use_the_export_ids() {
        for language in [None, Some(""), Some("auto")] {
            assert_eq!(language_id(language), Some(0));
        }
        assert_eq!(language_id(Some("zh")), Some(3));
        assert!(!supports(Some("fr")));
    }
    #[test]
    fn blank_separated_repetitions_survive() {
        let logits = [0, 0, 0, 0, 1, 1, 0, 1]
            .into_iter()
            .flat_map(|x| if x == 1 { [0., 5.] } else { [5., 0.] })
            .collect::<Vec<_>>();
        let words = decode(&logits, &["".into(), "嗯".into()]);
        assert_eq!(words.len(), 2);
        assert_eq!(words[1].time, 0.18);
    }
    #[test]
    fn long_recordings_split_at_quiet_audio() {
        let mut audio = vec![1.; 80 * RATE];
        audio[66 * RATE..67 * RATE].fill(0.);
        assert!((66 * RATE..67 * RATE).contains(&window(&audio)));
    }
}
