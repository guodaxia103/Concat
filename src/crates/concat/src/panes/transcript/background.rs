// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Concat contributors

//! Recover sentence breaks above the normal silence ceiling. The extra audio
//! read runs on the listening worker, never while redrawing or planning cuts.
use super::{AtomicBool, Ordering, Path, Pauses, Said, Sound, Word};
use concat_media::samples::{AudioDecoder, AudioOptions, SampleFormat};

const TAIL: f64 = 0.30;

fn candidate(sound: &Sound, left: &Word, right: &Word) -> Option<(f64, f64)> {
    if !(0.65..=1.8).contains(&(right.start - left.end))
        || left.confidence < 0.85
        || right.confidence < 0.85
        || !left
            .text
            .trim_end()
            .ends_with(['。', '！', '？', '!', '?', '.'])
    {
        return None;
    }
    // VAD can detect the next sentence late under music. Always stop at
    // the earlier of its onset and the next token. An
    // untranscribed interjection between them vetoes the entire candidate.
    let i = sound.speech.partition_point(|s| s.0 <= left.end);
    let prev = sound.speech.get(i.checked_sub(1)?)?;
    let next = sound.speech.get(i)?;
    let a = prev.1.max(left.end);
    let b = next.0.min(right.start);
    if prev.1 < left.end - 0.18 || next.0 > right.start + 1.0 || next.1 < right.start || b - a < 0.6
    {
        return None;
    }
    let level = |x, y, percent: usize| {
        let mut db = sound.levels_in(x, y).to_vec();
        let k = db.len() * percent / 100;
        (!db.is_empty()).then(|| i32::from(*db.select_nth_unstable(k).1))
    };
    let bed = level(a, b, 50)?;
    let before = level(left.end - 0.45, left.end, 75)?;
    let after = level(right.start, right.start + 0.45, 75)?;
    if !(-40..=-19).contains(&bed)
        || bed + 4 > before.min(after)
        || level(a + 0.1, b - 0.15, 95)? > bed + 5
    {
        return None;
    }
    Some((a, b))
}

fn verify(
    file: &Path,
    stream: Option<u32>,
    (a, b): (f64, f64),
    cancel: &AtomicBool,
) -> Option<bool> {
    // Include the attack just before the proposed cut for better detection
    // of short, masked syllables. Leave extra room for the next breath.
    let start = (a - 0.06).max(0.);
    let duration = b - TAIL + 0.04 - start;
    let mut audio = AudioDecoder::open(
        file,
        &AudioOptions {
            start: Some(start),
            duration: Some(duration),
            rate: 16000,
            channels: 1,
            format: SampleFormat::F32,
            stream: stream.map(|s| s as usize),
            ..Default::default()
        },
    )
    .ok()?;
    let mut samples = Vec::new();
    while let Some(chunk) = audio.next_f32().ok()? {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        samples.extend(chunk);
    }
    if samples.len() + 2 < (duration * 16000.).round() as usize {
        return None;
    }
    Some(concat_speech::sensevoice::steady_background(&samples))
}

pub(super) fn find(
    file: &Path,
    stream: Option<u32>,
    sound: &Sound,
    said: &Said,
    cancel: &AtomicBool,
) -> Vec<(f64, f64)> {
    said.words
        .windows(2)
        .take_while(|_| !cancel.load(Ordering::Relaxed))
        .filter_map(|w| candidate(sound, &w[0], &w[1]))
        .filter(|&gap| verify(file, stream, gap, cancel) == Some(true))
        .collect()
}

pub(super) fn add(
    gaps: &[(f64, f64)],
    said: &Said,
    settings: &Pauses,
    (from, to): (f64, f64),
    cuts: &mut Vec<(f64, f64)>,
) {
    for &(a, b) in gaps {
        if a < from || b > to || b - a < settings.shortest {
            continue;
        }
        let start = a + settings.keep.max(0.12);
        let end = b - settings.keep.max(TAIL);
        let i = said.words.partition_point(|w| w.end <= start);
        if end - start < 0.2
            || said.words.get(i).is_some_and(|w| w.start < end)
            || cuts.iter().any(|&(x, y)| x < b && y > a)
        {
            continue;
        }
        cuts.push((start, end));
    }
    if !gaps.is_empty() {
        cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(start: f64, end: f64) -> Word {
        Word {
            start,
            end,
            text: "好。".into(),
            confidence: 0.98,
            keyword: false,
        }
    }

    #[test]
    fn requires_a_sentence_boundary_and_one_uninterrupted_vad_gap() {
        let mut sound = Sound {
            seconds: 3.,
            levels: vec![-23; 300],
            speech: vec![(0., 1.), (1.9, 3.)],
        };
        sound.levels[100..190].fill(-31);
        let (mut left, right) = (word(0.75, 0.98), word(1.95, 2.2));
        assert_eq!(candidate(&sound, &left, &right), Some((1., 1.9)));
        left.text = "好".into();
        assert_eq!(candidate(&sound, &left, &right), None);
        left.text.push('。');
        sound.levels[135..151].fill(-19);
        assert_eq!(candidate(&sound, &left, &right), None);
        sound.levels[135..151].fill(-31);
        sound.speech.insert(1, (1.68, 1.81));
        assert_eq!(candidate(&sound, &left, &right), None);
    }

    #[test]
    fn respects_edits_realignments_padding_and_existing_suggestions() {
        let mut said = Said::default();
        let mut settings = Pauses::default();
        let plan = |s: &Said, p: &Pauses, from, mut cuts: Vec<(f64, f64)>| {
            add(&[(1., 2.)], s, p, (from, 3.), &mut cuts);
            cuts
        };
        assert_eq!(plan(&said, &settings, 0., vec![]), vec![(1.12, 1.70)]);
        assert_eq!(
            plan(&said, &settings, 0., vec![(1.3, 1.6)]),
            vec![(1.3, 1.6)]
        );
        assert!(plan(&said, &settings, 1.2, vec![]).is_empty());
        settings.shortest = 1.2;
        assert!(plan(&said, &settings, 0., vec![]).is_empty());
        settings.shortest = 0.6;
        settings.keep = 0.3;
        assert_eq!(plan(&said, &settings, 0., vec![]), vec![(1.3, 1.7)]);
        said.words.push(word(1.6, 1.8));
        assert!(plan(&said, &settings, 0., vec![]).is_empty());
    }
}
