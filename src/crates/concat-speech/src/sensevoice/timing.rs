// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Concat contributors

//! CTC spikes are 60 ms apart. Refine the onset of an isolated hesitation
//! at the local energy trough, and never stretch a syllable across silence.
use super::{Emission, RATE};
use crate::words::Word;

fn trough(audio: &[f32], from: f64, to: f64) -> Option<f64> {
    let start = (from * RATE as f64) as usize;
    let end = ((to * RATE as f64) as usize).min(audio.len());
    let step = RATE / 100;
    let mut peak = 0f32;
    let mut min = f32::MAX;
    let mut at = 0;
    for i in (start..end.saturating_sub(3 * step)).step_by(step) {
        let e = audio[i..i + 3 * step].iter().map(|x| x * x).sum::<f32>();
        peak = peak.max(e);
        if e < min {
            min = e;
            at = i + step * 2;
        }
    }
    (min < peak * 0.55).then_some(at as f64 / RATE as f64)
}

pub(super) fn words(tokens: Vec<Emission>, audio: &[f32], offset: f64) -> Vec<Word> {
    let length = audio.len() as f64 / RATE as f64;
    let mut out: Vec<Word> = Vec::new();
    for (i, t) in tokens.iter().enumerate() {
        let text = t.piece.trim_start_matches('▁').trim();
        if text.is_empty() {
            continue;
        }
        let next = tokens.get(i + 1).map_or(length, |n| n.time).min(length);
        let mut start = (t.time - 0.03).max(0.);
        if start >= length {
            break;
        }
        if !text.chars().any(char::is_alphanumeric) {
            if let Some(w) = out.last_mut() {
                w.text.push_str(text);
            }
            continue;
        }
        let hesitation = matches!(text, "嗯" | "呃" | "唔" | "额");
        if hesitation
            && next - start > 0.7
            && let Some(valley) = trough(audio, start, start + 0.36)
        {
            start = valley;
        }
        let mut end = (next - 0.03).max(start + 0.03).min(length);
        let cap = if hesitation {
            0.64
        } else if text.is_ascii() {
            0.65
        } else {
            0.38
        };
        if end - start > cap + 0.12 {
            end = trough(audio, start + cap - 0.12, start + cap + 0.12).unwrap_or(start + cap);
        }
        if let Some(w) = out.last_mut() {
            w.end = w.end.min(start);
            // Keep SentencePiece continuations together (hel + lo, A + I).
            if !t.piece.starts_with('▁')
                && text.is_ascii()
                && w.text.is_ascii()
                && w.text.ends_with(|c: char| c.is_ascii_alphanumeric())
                && start - w.end < 0.22
            {
                w.text.push_str(text);
                w.end = end;
                w.confidence = w.confidence.min(t.confidence);
                continue;
            }
        }
        out.push(Word {
            start,
            end,
            text: text.into(),
            confidence: t.confidence,
            keyword: false,
        });
    }
    for w in &mut out {
        w.start += offset;
        w.end += offset;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clip_relative_monotone_words_and_punctuation() {
        let tokens = [
            ("▁hel", 0.),
            ("lo", 0.12),
            ("，", 0.24),
            ("嗯", 0.36),
            ("今", 1.86),
            ("天", 1.98),
        ]
        .into_iter()
        .map(|(p, time)| Emission {
            piece: p.into(),
            time,
            confidence: 0.9,
        })
        .collect();
        let w = words(tokens, &vec![0.; 2 * RATE], 9.);
        assert_eq!(w[0].text, "hello，");
        assert_eq!(w.len(), 4);
        assert!(w[1].end < 10.1 && w[0].start == 9. && w[3].end <= 11.);
        assert!(w.windows(2).all(|p| p[0].end <= p[1].start));
    }
}
