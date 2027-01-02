// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Concat contributors

//! Recover sentence breaks above the normal silence ceiling. The extra audio
//! read runs on the listening worker, never while redrawing or planning cuts.
use super::{AtomicBool, Ordering, Path, Pauses, Said, Sound, Word};
use concat_media::samples::{AudioDecoder, AudioOptions, SampleFormat};

use concat_footage::sound::LEVELS;
use concat_footage::store::{Fact, Key, Store};
use concat_footage::transcript::BackgroundGap;
use concat_speech::sensevoice::{
    Background, background_kind, masked_pause_for_review, stable_speech_bands,
    suppress_floor_for_vad,
};
use std::hash::{DefaultHasher, Hash, Hasher};

const TAIL: f64 = 0.30;

fn level(sound: &Sound, x: f64, y: f64, percent: usize) -> Option<i32> {
    let mut db = sound.levels_in(x, y).to_vec();
    let k = db.len() * percent / 100;
    (!db.is_empty()).then(|| i32::from(*db.select_nth_unstable(k).1))
}

fn sentence_end(left: &Word) -> bool {
    left.text
        .trim_end()
        .ends_with(['。', '！', '？', '!', '?', '.'])
}

// A loud motor can leave an entire sentence unmarked by VAD. Only consider
// a fully transcribed gap with strong tokens, a lower noise floor and no
// detected speech between the two protected word boundaries.
fn masked_window(sound: &Sound, said: &Said, left: &Word, right: &Word) -> Option<(f64, f64)> {
    let (a, b) = (left.end, right.start);
    let bounded = (0.85..=1.8).contains(&(b - a)) && a >= 0.45 && b + 0.45 <= sound.seconds;
    let confident = left.confidence >= 0.95 && right.confidence >= 0.95;
    if !bounded || !confident || !sentence_end(left) {
        return None;
    }
    if !said
        .heard
        .iter()
        .any(|&(start, end)| start <= left.start && end >= right.end)
    {
        return None;
    }
    // VAD can trail an adjacent word. Trim to its edge, but veto an
    // independent voice anywhere inside the protected interval.
    let (mut start, mut end) = (a + 0.10, b - 0.10);
    let i = sound.speech.partition_point(|&(_, y)| y <= start);
    for &(x, y) in &sound.speech[i..] {
        if x >= end {
            break;
        }
        if x <= a && y <= a + 0.35 {
            start = start.max(y);
        } else if y >= b && x >= b - 0.35 {
            end = end.min(x);
        } else {
            return None;
        }
    }
    if end - start < 0.60 {
        return None;
    }
    let bed = level(sound, a, b, 50)?;
    ((-30..=-19).contains(&bed)
        && level(sound, a - 0.45, a, 75).is_some_and(|v| v >= bed + 2)
        && level(sound, b, b + 0.45, 75).is_some_and(|v| v >= bed + 2)
        && level(sound, a + 0.1, b - 0.15, 95).is_some_and(|v| v <= bed + 4))
    .then_some((start, end))
}

// A steady bed may be louder than the pause detector's quiet threshold.
// Without punctuation, intersect both detectors and only offer a listen.
fn flat_window(sound: &Sound, left: &Word, right: &Word) -> Option<(f64, f64)> {
    if right.start - left.end < 0.65 {
        return None;
    }
    let i = sound.speech.partition_point(|s| s.0 <= left.end);
    let start = sound.speech.get(i.checked_sub(1)?)?.1.max(left.end);
    let end = sound.speech.get(i)?.0.min(right.start);
    if !(0.65..=3.).contains(&(end - start)) {
        return None;
    }
    let db = sound.levels_in(start, end);
    let bed = *db.iter().min()?;
    if !(-40..=-19).contains(&bed) {
        return None;
    }
    // Allow delayed VAD release, but never bridge an intervening attack.
    let n = db.iter().rev().take_while(|&&v| v <= bed + 2).count();
    let start = (end - n as f64 / LEVELS as f64).max(start);
    (end - start >= 0.65).then_some((start, end))
}

fn candidate(sound: &Sound, left: &Word, right: &Word) -> Option<(f64, f64, bool)> {
    if !(0.65..=1.8).contains(&(right.start - left.end))
        || left.confidence < 0.85
        || right.confidence < 0.85
        || !sentence_end(left)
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
    let level = |a, b, p| level(sound, a, b, p);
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

#[derive(serde::Serialize, serde::Deserialize)]
struct Checked {
    probes: u64,
    gaps: Vec<BackgroundGap>,
}

impl Fact for Checked {
    const KIND: &'static str = "background";
    const VERSION: u32 = 5;
}

enum Check {
    Masked,
    Flat,
    Core {
        marginal: bool,
        edges: Option<(f64, f64)>,
    },
}

struct Probe {
    from: f64,
    to: f64,
    check: Check,
    gap: BackgroundGap,
}

impl Probe {
    fn bounds(&self) -> (f64, f64) {
        if let Check::Core {
            edges: Some((a, b)),
            ..
        } = self.check
        {
            (self.from.min(a), self.to.max(b))
        } else {
            (self.from, self.to)
        }
    }
}

fn read(
    file: &Path,
    stream: Option<u32>,
    (start, end): (f64, f64),
    cancel: &AtomicBool,
) -> Option<Vec<f32>> {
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
    Some(samples)
}

// Keep this separate from Sound: only SenseVoice uses the second pass.
#[derive(serde::Serialize, serde::Deserialize)]
struct Retry(Vec<(f64, f64)>);

impl Fact for Retry {
    const KIND: &'static str = "vad-retry";
    const VERSION: u32 = 1;
}

fn variant(stream: Option<u32>) -> String {
    format!(
        "{}{}",
        stream.unwrap_or(0),
        concat_speech::SENSEVOICE_REVISION
    )
}

/// Only retry short, loud clips where the first detector found no speech.
/// Pre-emphasis is temporary. The original waveform, levels and media cache
/// stay untouched. Do not treat a solitary transient as a speaker.
pub(super) fn retry_empty(
    dirs: &concat_host::dirs::AppDirs,
    file: &Path,
    stream: Option<u32>,
    sound: &mut Sound,
    cancel: &AtomicBool,
) {
    if !sound.speech.is_empty()
        || !(3.0..=120.0).contains(&sound.seconds)
        || cancel.load(Ordering::Relaxed)
    {
        return;
    }
    let Some(floor) = level(sound, 0., sound.seconds, 10) else {
        return;
    };
    if !(-32..=-20).contains(&floor)
        || level(sound, 0., sound.seconds, 95).is_none_or(|v| v < floor + 5)
    {
        return;
    }
    let store = Store::open(dirs);
    let key = Key::read(file, cancel).ok();
    let which = variant(stream);
    if let Some(retry) = key.as_ref().and_then(|key| store.get::<Retry>(key, &which)) {
        sound.speech = retry.0;
        return;
    }
    if cancel.load(Ordering::Relaxed) {
        return;
    }
    let Some(raw) = read(file, stream, (0., sound.seconds), cancel) else {
        return;
    };
    let detect = |samples: &[f32]| {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let spans = concat_speech::transcribe::speech_in(dirs, samples).ok()?;
        if spans.len() >= 2 && spans.iter().map(|(a, b)| b - a).sum::<f64>() >= 1.5 {
            Some(spans)
        } else {
            Some(Vec::new())
        }
    };
    let mut emphasized = raw.clone();
    for i in 1..raw.len() {
        emphasized[i] = ((raw[i] - 0.75 * raw[i - 1]) * 1.75).clamp(-1., 1.);
    }
    let spans = detect(&emphasized);
    drop(emphasized);
    let complete = spans.is_some();
    let spans = spans.filter(|s| !s.is_empty()).or_else(|| {
        let filtered = suppress_floor_for_vad(&raw, cancel)?;
        detect(&filtered)
    });
    if let Some(spans) = spans
        && !cancel.load(Ordering::Relaxed)
    {
        let retry = Retry(spans);
        if complete && let Some(key) = key {
            store.put(&key, &which, &retry);
        }
        sound.speech = retry.0;
    }
}

pub(super) fn find(
    dirs: &concat_host::AppDirs,
    file: &Path,
    stream: Option<u32>,
    sound: &Sound,
    said: &Said,
    cancel: &AtomicBool,
) -> Vec<BackgroundGap> {
    let mut probes = Vec::new();
    if let Some(first) = said.words.first()
        && (0.5..=1.5).contains(&first.start)
        && first.confidence >= 0.75
        && said.heard.first().is_some_and(|range| range.0 <= 0.)
        && sound.speech.first().is_some_and(|s| s.0 >= first.start)
        && !cancel.load(Ordering::Relaxed)
    {
        // A missed opening word is especially costly. Never preselect.
        probes.push(Probe {
            from: 0.,
            to: first.start - 0.08,
            check: Check::Core {
                marginal: true,
                edges: None,
            },
            gap: BackgroundGap {
                start: 0.,
                end: first.start,
                review: true,
            },
        });
    }
    for w in said.words.windows(2) {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let edges = (w[0].end + 0.06, w[1].start - 0.22);
        let Some((start, end, marginal)) = candidate(sound, &w[0], &w[1]) else {
            if let Some((start, end)) = masked_window(sound, said, &w[0], &w[1]) {
                probes.push(Probe {
                    from: edges.0,
                    to: edges.1,
                    check: Check::Masked,
                    gap: BackgroundGap {
                        start,
                        end,
                        review: true,
                    },
                });
            } else if let Some((start, end)) = flat_window(sound, &w[0], &w[1]) {
                probes.push(Probe {
                    from: start + 0.06,
                    to: end - 0.08,
                    check: Check::Flat,
                    gap: BackgroundGap {
                        start,
                        end,
                        review: true,
                    },
                });
            }
            continue;
        };
        // Under strong noise VAD may release late. Inspect more audio than
        // the cut but never move the cut into either voiced stretch.
        let short = end - start < 0.6;
        probes.push(Probe {
            from: (start - 0.06).min(w[0].end + 0.16).max(0.),
            to: end - tail(short) + 0.04,
            check: Check::Core {
                marginal,
                edges: (w[1].start - w[0].end >= 0.85).then_some(edges),
            },
            gap: BackgroundGap {
                start,
                end,
                review: short,
            },
        });
    }
    if probes.is_empty() || cancel.load(Ordering::Relaxed) {
        return Vec::new();
    }
    let mut hash = DefaultHasher::new();
    for probe in &probes {
        for time in [probe.from, probe.to, probe.gap.start, probe.gap.end] {
            ((time * 16000.).round() as u64).hash(&mut hash);
        }
        std::mem::discriminant(&probe.check).hash(&mut hash);
        if let Check::Core { marginal, edges } = probe.check {
            (marginal, edges.map(|(a, b)| (a.to_bits(), b.to_bits()))).hash(&mut hash);
        }
        probe.gap.review.hash(&mut hash);
    }
    let signature = hash.finish();
    let store = Store::open(dirs);
    let key = Key::read(file, cancel).ok();
    let which = variant(stream);
    if let Some(checked) = key
        .as_ref()
        .and_then(|key| store.get::<Checked>(key, &which))
        && checked.probes == signature
    {
        return checked.gaps;
    }
    let mut checked = Checked {
        probes: signature,
        gaps: Vec::new(),
    };
    let mut complete = true;
    // Coalesce nearby candidates without decoding the entire file between
    // distant sentences. Keep at most 16 seconds of mono samples per read.
    let mut rest = probes.as_slice();
    while let Some(first) = rest.first() {
        if cancel.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let (mut from, mut to) = first.bounds();
        let mut n = 1;
        while let Some(next) = rest.get(n) {
            let (a, b) = next.bounds();
            if a > to + 3. || b.max(to) - from.min(a) > 16. {
                break;
            }
            from = from.min(a);
            to = to.max(b);
            n += 1;
        }
        let batch = &rest[..n];
        rest = &rest[n..];
        let Some(samples) = read(file, stream, (from, to), cancel) else {
            complete = false;
            continue;
        };
        let index = |t: f64| (((t - from) * 16000.).round() as usize).min(samples.len());
        for probe in batch {
            if cancel.load(Ordering::Relaxed) {
                return Vec::new();
            }
            let Some(audio) = samples.get(index(probe.from)..index(probe.to)) else {
                continue;
            };
            let review = match probe.check {
                Check::Masked if masked_pause_for_review(audio) => true,
                Check::Flat if stable_speech_bands(audio) => true,
                Check::Masked | Check::Flat => continue,
                Check::Core { marginal, edges } => {
                    let Some(kind) = background_kind(audio) else {
                        continue;
                    };
                    // The wider window may reveal a short onset that was
                    // already present at one edge of an otherwise steady core.
                    if let Some((a, b)) = edges
                        && !samples
                            .get(index(a)..index(b))
                            .is_some_and(stable_speech_bands)
                    {
                        continue;
                    }
                    if marginal && kind == Background::Steady {
                        continue;
                    }
                    probe.gap.review || kind == Background::Review
                }
            };
            checked.gaps.push(BackgroundGap {
                review,
                ..probe.gap
            });
        }
    }
    if let Some(key) = key
        && complete
        && !cancel.load(Ordering::Relaxed)
    {
        store.put(&key, &which, &checked);
    }
    checked.gaps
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
    fn a_uniform_floor_needs_both_voice_boundaries_and_no_attack() {
        let mut sound = Sound {
            seconds: 3.,
            levels: vec![-28; 300],
            speech: vec![(0., 1.1), (2., 3.)],
        };
        let (left, right) = (word(0.8, 1.), word(2., 2.2));
        assert_eq!(flat_window(&sound, &left, &right), Some((1.1, 2.)));
        sound.levels[160] = -20;
        assert!(flat_window(&sound, &left, &right).is_none());
        sound.levels[160] = -28;
        sound.speech.pop();
        assert!(flat_window(&sound, &left, &right).is_none());
    }

    #[test]
    fn missing_vad_requires_a_contiguous_transcript_and_no_voice_near_the_gap() {
        let mut sound = Sound {
            seconds: 3.,
            levels: (0..300)
                .map(|i| if (100..200).contains(&i) { -25 } else { -23 })
                .collect(),
            speech: vec![],
        };
        let (left, right) = (word(0.8, 1.), word(2., 2.2));
        let mut said = Said {
            heard: vec![(0., 1.1), (1.9, 3.)],
            ..Default::default()
        };
        assert_eq!(masked_window(&sound, &said, &left, &right), None);
        said.heard = vec![(0., 3.)];
        assert_eq!(
            masked_window(&sound, &said, &left, &right),
            Some((1.1, 1.9))
        );
        sound.speech.push((0., 1.28));
        assert_eq!(
            masked_window(&sound, &said, &left, &right),
            Some((1.28, 1.9))
        );
        sound.speech.push((1.35, 1.55));
        assert_eq!(masked_window(&sound, &said, &left, &right), None);
        sound.speech.clear();
        sound.levels[140..158].fill(-18);
        assert_eq!(masked_window(&sound, &said, &left, &right), None);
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
