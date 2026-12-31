// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Concat contributors

//! Recover sentence breaks above the normal silence ceiling. The extra audio
//! read runs on the listening worker, never while redrawing or planning cuts.
use super::{AtomicBool, Ordering, Path, Pauses, Said, Sound, Word};
use concat_media::samples::{AudioDecoder, AudioOptions, SampleFormat};

use concat_footage::transcript::BackgroundGap;
use concat_speech::sensevoice::{Background, background_kind};

const TAIL: f64 = 0.30;

fn candidate(sound: &Sound, left: &Word, right: &Word) -> Option<(f64, f64, bool)> {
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
    // the earlier of its onset and the next token. An untranscribed
    // interjection between them vetoes the entire candidate.
    let i = sound.speech.partition_point(|s| s.0 <= left.end);
    let prev = sound.speech.get(i.checked_sub(1)?)?;
    let next = sound.speech.get(i)?;
    let a = prev.1.max(left.end);
    let b = next.0.min(right.start);
    if prev.1 < left.end - 0.18 || next.0 > right.start + 1.0 || next.1 < right.start || b - a < 0.5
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
    let contrast = before.min(after) - bed;
    let rise = level(a + 0.1, b - 0.15, 95)? - bed;
    if !(-40..=-19).contains(&bed) || contrast < 3 || rise > 7 {
        return None;
    }
    // Keep the original automatic thresholds. A shallow dip or an uneven
    // floor needs both a masked-noise signature and individual review.
    Some((a, b, contrast < 4 || rise > 5))
}

fn verify(
    file: &Path,
    stream: Option<u32>,
    (start, end): (f64, f64),
    cancel: &AtomicBool,
) -> Option<Background> {
    let duration = end - start;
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
    background_kind(&samples)
}

pub(super) fn find(
    file: &Path,
    stream: Option<u32>,
    sound: &Sound,
    said: &Said,
    cancel: &AtomicBool,
) -> Vec<BackgroundGap> {
    let mut gaps = Vec::new();
    if let Some(first) = said.words.first()
        && (0.5..=1.5).contains(&first.start)
        && first.confidence >= 0.75
        && said.heard.first().is_some_and(|range| range.0 <= 0.)
        && sound.speech.first().is_some_and(|s| s.0 >= first.start)
        && !cancel.load(Ordering::Relaxed)
        && verify(file, stream, (0., first.start - 0.08), cancel) == Some(Background::Review)
    {
        // A missed opening word is especially costly. Never preselect.
        gaps.push(BackgroundGap {
            start: 0.,
            end: first.start,
            review: true,
        });
    }
    for w in said.words.windows(2) {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Some((start, end, marginal)) = candidate(sound, &w[0], &w[1]) else {
            continue;
        };
        // Under strong noise VAD may release late. Inspect more audio than
        // the cut but never move the cut into either voiced stretch.
        let short = end - start < 0.6;
        let probe = (
            (start - 0.06).min(w[0].end + 0.16).max(0.),
            end - tail(short) + 0.04,
        );
        if let Some(kind) = verify(file, stream, probe, cancel)
            && (!marginal || kind == Background::Review)
        {
            gaps.push(BackgroundGap {
                start,
                end,
                review: short || kind == Background::Review,
            });
        }
    }
    gaps
}

fn tail(short: bool) -> f64 {
    if short { 0.22 } else { TAIL }
}

pub(super) fn add(
    gaps: &[BackgroundGap],
    said: &Said,
    settings: &Pauses,
    (from, to): (f64, f64),
    cuts: &mut Vec<(f64, f64)>,
) -> Vec<(f64, f64)> {
    let mut review = Vec::new();
    for &BackgroundGap {
        start: a,
        end: b,
        review: manual,
    } in gaps
    {
        if a < from || b > to || b - a < settings.shortest {
            continue;
        }
        let start = if a == 0. {
            0.
        } else {
            a + settings.keep.max(0.12)
        };
        let end = b - settings.keep.max(tail(a > 0. && b - a < 0.6));
        let i = said.words.partition_point(|w| w.end <= start);
        if end - start < 0.15
            || said.words.get(i).is_some_and(|w| w.start < end)
            || cuts.iter().any(|&(x, y)| x < b && y > a)
        {
            continue;
        }
        if manual {
            review.push((start, end));
        } else {
            cuts.push((start, end));
        }
    }
    if !gaps.is_empty() {
        cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
    review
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
        assert_eq!(candidate(&sound, &left, &right), Some((1., 1.9, false)));
        sound.levels[135..151].fill(-25);
        assert_eq!(candidate(&sound, &left, &right), Some((1., 1.9, true)));
        sound.levels[135..151].fill(-31);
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
    fn delayed_release_keeps_a_review_only_cut_inside_the_vad_gap() {
        let sound = Sound {
            seconds: 3.,
            levels: (0..300)
                .map(|i| if (130..182).contains(&i) { -30 } else { -20 })
                .collect(),
            speech: vec![(0., 1.3), (1.82, 3.)],
        };
        let (left, right) = (word(0.8, 1.0), word(1.82, 2.));
        let (start, end, marginal) = candidate(&sound, &left, &right).unwrap();
        assert!(!marginal);
        let gaps = [BackgroundGap {
            start,
            end,
            review: true,
        }];
        let settings = Pauses {
            shortest: 0.4,
            keep: 0.12,
        };
        let mut automatic = Vec::new();
        let review = add(&gaps, &Said::default(), &settings, (0., 3.), &mut automatic);
        assert!(automatic.is_empty());
        assert_eq!(review.len(), 1);
        assert!(review[0].0 >= start + settings.keep && review[0].1 <= end - 0.2);
        assert!(
            add(
                &gaps,
                &Said::default(),
                &Pauses::default(),
                (0., 3.),
                &mut automatic
            )
            .is_empty()
        );
    }

    #[test]
    fn respects_edits_realignments_padding_and_existing_suggestions() {
        let mut said = Said::default();
        let mut settings = Pauses::default();
        let plan = |s: &Said, p: &Pauses, from, mut cuts: Vec<(f64, f64)>| {
            add(
                &[BackgroundGap {
                    start: 1.,
                    end: 2.,
                    review: false,
                }],
                s,
                p,
                (from, 3.),
                &mut cuts,
            );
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
