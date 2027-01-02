// SPDX-License-Identifier: AGPL-3.0-or-later

//! Refine approximate local CTC timings. All measurements are in the source
//! clock; only mapped timeline positions are used by the editor.
use super::*;
use concat_footage::sound::LEVELS;
use concat_footage::transcript::What;

/// Round the display once, before carrying into minutes and hours. Seeking
/// and editing always use the original ticks.
pub(crate) fn timestamp(at: Tick) -> String {
    const UNIT: u64 = (concat_doc::TICKS_PER_SECOND / 100) as u64;
    let hundredths = (at.get().max(0) as u64 + UNIT / 2) / UNIT;
    let secs = hundredths / 100;
    let fraction = hundredths % 100;
    let minutes = secs / 60 % 60;
    let seconds = secs % 60;
    if secs < 3600 {
        format!("{minutes:02}:{seconds:02}.{fraction:02}")
    } else {
        format!("{}:{minutes:02}:{seconds:02}.{fraction:02}", secs / 3600)
    }
}

/// The first CTC token often starts in the blank preceding the sound. Use
/// sustained energy, bounded by the first token. A continuous utterance
/// has no clear attack, so use the centre of the first encoder interval.
fn previous_onset(sound: &Sound, word: &Word, floor: i8) -> f64 {
    let width = (word.end - word.start).clamp(0., 0.24);
    let bins = sound.levels_in(word.start, word.start + width);
    let Some(i) = bins.windows(3).position(|w| w.iter().all(|&v| v > floor)) else {
        return word.start;
    };
    let attack = i as f64 / LEVELS as f64;
    let delay = if i <= 1 { width * 0.5 } else { attack + 0.02 };
    word.start + delay.min(width * 0.8)
}

// A short token may end during the consonant. Allow two more bins to
// confirm the attack, but never borrow a start from the next token.
fn onset(sound: &Sound, word: &Word, floor: i8) -> f64 {
    let width = (word.end - word.start).clamp(0., 0.24);
    let bins = sound.levels_in(word.start, word.start + width + 0.02);
    let Some(i) = bins
        .windows(3)
        .position(|run| run.iter().all(|&v| v > floor))
    else {
        return word.start;
    };
    let hz = LEVELS as f64;
    let attack = i as f64 / hz;
    if attack >= width {
        return word.start;
    }
    let delay = if i <= 1 {
        width * 0.5
    } else if word.end - word.start >= 0.36
        && sound
            .speech
            .first()
            .is_some_and(|&(start, _)| (start - word.start).abs() < 0.08)
    {
        // Isolated, sustained opening word after a quiet lead-in. The
        // energy ramp can include a breath before the voiced part.
        (attack + 0.06).min(width * 0.75)
    } else {
        attack + 0.02
    };
    word.start + delay.min((width - 0.02).max(0.)).max(0.)
}

pub(super) fn caption_starts(doc: &Model, sequence: SequenceId, facts: &Facts, rows: &mut [Row]) {
    let clips: BTreeMap<_, _> = transcript::clips(doc, sequence).into_iter().collect();
    let floors: BTreeMap<_, _> = facts
        .iter()
        .filter_map(|(src, k)| Some((*src, k.quiet().level?.saturating_sub(9))))
        .collect();
    // Existing projects may have been authored on the original CTC boundary.
    let anchors: BTreeSet<_> = doc
        .lanes
        .index()
        .of(sequence)
        .filter(|(lane, _)| manuscript::review_lane(doc, *lane))
        .flat_map(|(lane, _)| doc.items.index().on_lane(lane).map(|(_, start, _)| start))
        .collect();
    for row in rows {
        let Some(Piece::Said(first)) = row.pieces.first() else {
            continue;
        };
        if anchors.contains(&row.at) || row.at != first.from {
            continue;
        }
        let What::Word(i) = first.spot.what else {
            continue;
        };
        let Some(source) = clips.get(&first.spot.clip) else {
            continue;
        };
        let Some(known) = facts.get(source) else {
            continue;
        };
        let Some(said) = known.said.as_ref().filter(|s| !s.exact) else {
            continue;
        };
        let (Some(word), Some(&floor), Some(item)) = (
            said.words.get(i),
            floors.get(source),
            doc.items.get(first.spot.clip),
        ) else {
            continue;
        };
        let map_start = |start| {
            let (at, _) =
                concat_doc::commands::plays(item, doc_view::tick(start), doc_view::tick(word.end))?;
            (at > row.at && at < first.to).then_some(at)
        };
        // A previously published and proofread title is authoritative.
        let old = (!anchors.is_empty())
            .then(|| map_start(previous_onset(&known.sound, word, floor)))
            .flatten()
            .filter(|at| anchors.contains(at));
        if let Some(at) = old.or_else(|| map_start(onset(&known.sound, word, floor))) {
            row.at = at;
        }
    }
}

/// Presentation only. A CTC token can finish before its vowel has decayed.
/// Bridge brief flashes, then leave most of a real pause clear. A long
/// final token already includes its tail, so it needs no extra reading time.
fn reading_tail(gap: f64, token: f64) -> f64 {
    if gap <= 0.0 || token + 1e-6 >= 0.36 {
        return 0.0;
    }
    if gap <= 0.12 {
        return gap;
    }
    (gap * 0.35).clamp(0.09, 0.18)
}

/// Compression of long syllables is useful for highlighting but must not
/// turn a sustained vowel into a longer silence. Require continuous energy
/// in the last encoder interval, not just a single peak.
fn voiced_tail(sound: &Sound, end: f64, floor: i8) -> bool {
    let tail = sound.levels_in(end - 0.06, end);
    tail.len() >= 5 && tail.iter().all(|&level| level > floor)
}

/// Keep presentation ends separate from the ASR word spots used by ripple
/// edits. A native subtitle already on the timeline owns its exact end.
pub(super) fn caption_ends(
    doc: &Model,
    sequence: SequenceId,
    rows: &[Row],
    facts: &Facts,
    approximate: bool,
) -> BTreeMap<Tick, Tick> {
    let mut ends = BTreeMap::new();
    for (lane, _) in doc.lanes.index().of(sequence) {
        if manuscript::review_lane(doc, lane) && doc.lanes.get(lane).is_some_and(|l| l.visible) {
            for (_, start, end) in doc.items.index().on_lane(lane) {
                ends.insert(start, end);
            }
        }
    }
    if !ends.is_empty() || !approximate {
        return ends;
    }
    let mut floors = BTreeMap::new();
    let mut spoken = rows
        .iter()
        .filter(|r| matches!(r.pieces.first(), Some(Piece::Said(_))))
        .peekable();
    while let Some(row) = spoken.next() {
        let Some(Piece::Said(last)) = row.pieces.last() else {
            continue;
        };
        ends.insert(row.at, last.to);
        if last.filler.is_some() || !last.text.chars().any(|c| ('一'..='鿿').contains(&c)) {
            continue;
        }
        let What::Word(i) = last.spot.what else {
            continue;
        };
        let Some(item) = doc.items.get(last.spot.clip) else {
            continue;
        };
        let Some(cut) = concat_footage::edits::cut_of(item) else {
            continue;
        };
        let source = (cut.media, cut.stream);
        let Some(known) = facts.get(&source) else {
            continue;
        };
        let Some(word) = known
            .said
            .as_ref()
            .filter(|s| !s.exact)
            .and_then(|s| s.words.get(i))
        else {
            continue;
        };
        let Some(bound) = item.end() else { continue };
        let stop = spoken.peek().map_or(bound, |next| next.at.min(bound));
        if last.to >= stop {
            continue;
        }
        let gap = seconds(stop - last.to);
        if word.end - word.start >= 0.42
            && let Some(floor) = *floors
                .entry(source)
                .or_insert_with(|| known.quiet().level.map(|v| v.saturating_sub(9)))
            && voiced_tail(&known.sound, word.end, floor)
            && let Some((_, end)) = concat_doc::commands::plays(
                item,
                doc_view::tick(word.start),
                doc_view::tick(word.end),
            )
            && end > last.to
            && seconds(end - last.to) <= 0.18
        {
            ends.insert(row.at, end.min(stop));
            continue;
        }
        let hold = if stop == bound && gap <= 0.18 {
            gap
        } else {
            reading_tail(gap, word.end - word.start)
        };
        if hold > 0.0 {
            ends.insert(
                row.at,
                (last.to + (doc_view::tick(hold) - Tick::ZERO)).min(stop),
            );
        }
    }
    ends
}

/// A word gap alone can be a missed word. Require both a VAD gap and a
/// continuous low-energy interior. Keep the native decision under music.
pub(super) fn pauses(
    sound: &Sound,
    level: Option<i8>,
    said: &Said,
    settings: &Pauses,
    range: (f64, f64),
    cuts: &mut Vec<(f64, f64)>,
) {
    if said.exact {
        return;
    }
    let Some(level) = level else {
        return;
    };
    let floor = level.saturating_sub(12).min(-36);
    let (from, to) = range;
    let first = said.words.partition_point(|w| w.end <= from);
    let mut next = 0;
    // A detected pause that overlaps a word will be vetoed by the final
    // planner. Do not let it block a shorter, verified word-free interior.
    cuts.retain(|&(a, b)| {
        let i = said.words.partition_point(|w| w.end <= a);
        said.words.get(i).is_none_or(|w| w.start >= b)
    });
    cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut added = vec![];
    for pair in said.words[first..].windows(2) {
        let (a, b) = (pair[0].end, pair[1].start);
        if b >= to {
            break;
        }
        if a < from || b - a < (settings.shortest + 0.1).max(0.5) {
            continue;
        }
        let bins = sound.levels_in(a, b);
        let Some((idx, len)) = bins
            .split(|&v| v > floor)
            .scan(0usize, |pos, run| {
                let start = *pos;
                *pos += run.len() + 1;
                Some((start, run.len()))
            })
            .max_by_key(|&(_, n)| n)
        else {
            continue;
        };
        let left = a + idx as f64 / LEVELS as f64;
        let right = (left + len as f64 / LEVELS as f64).min(b);
        if right - left < settings.shortest.max(0.36) {
            continue;
        }
        // Restrict each proposal to one VAD gap. A quiet second voice can be
        // below the primary speaker's energy floor on either side of it.
        let first = sound.speech.partition_point(|&(_, e)| e <= left);
        let mut cursor = left;
        for &(onset, end) in &sound.speech[first..] {
            let stop = right.min(onset);
            if stop - cursor >= settings.shortest {
                let quiet = (cursor + settings.keep, stop - settings.keep);
                while next < cuts.len() && cuts[next].1 <= cursor {
                    next += 1;
                }
                if quiet.1 > quiet.0 && cuts.get(next).is_none_or(|span| span.0 >= stop) {
                    added.push(quiet);
                }
            }
            if end >= right {
                break;
            }
            cursor = end.max(cursor);
        }
    }
    cuts.extend(added);
}

/// SenseVoice can split two sentences that the VAD joins as one utterance.
/// Require two voiced anchors, a full quiet encoder step before the new
/// attack and uninterrupted low energy in between. Never use caption times.
pub(super) fn sentence_breaths(
    sound: &Sound,
    level: Option<i8>,
    said: &Said,
    settings: &Pauses,
    (from, to): (f64, f64),
    cuts: &mut Vec<(f64, f64)>,
) {
    const STEP: f64 = 0.06;
    if said.exact || settings.shortest > 0.5 {
        return;
    }
    let Some(level) = level else {
        return;
    };
    let floor = level.saturating_sub(12).min(-36);
    let first = said.words.partition_point(|w| w.end <= from);
    for pair in said.words[first..].windows(2) {
        let (left, right) = (&pair[0], &pair[1]);
        let (a, b) = (left.end, right.start);
        if b >= to {
            break;
        }
        // Allow at most one CTC step of uncertainty at a sentence boundary.
        if left.start < from
            || b - a < (settings.shortest - STEP).max(0.32)
            || b - a >= 0.5
            || left.confidence < 0.85
            || right.confidence < 0.85
            || !left
                .text
                .trim_end()
                .ends_with(['。', '！', '？', '!', '?', '.'])
        {
            continue;
        }
        let i = sound.speech.partition_point(|&(_, end)| end <= a);
        if !sound.speech.get(i).is_some_and(|&(s, e)| s <= a && b <= e)
            || !voiced_tail(sound, a, floor)
        {
            continue;
        }
        let bins = sound.levels_in(a, right.end.min(to).min(b + 3. * STEP));
        let Some(start) = bins.iter().position(|&v| v <= floor) else {
            continue;
        };
        let quiet = bins[start..].iter().take_while(|&&v| v <= floor).count();
        let attack = start + quiet;
        let hz = LEVELS as f64;
        let fade = a + start as f64 / hz;
        let rise = a + attack as f64 / hz;
        // A weak second voice can sit below the speaker-relative floor
        // for the whole gap. Require a real dip before the next attack,
        // even when the main voice is loud.
        let valley = floor.saturating_sub(12).min(-54);
        if rise < b
            || quiet as f64 / hz < (settings.shortest - STEP).max(0.32)
            || !bins[attack..]
                .get(..3)
                .is_some_and(|run| run.iter().all(|&v| v > floor))
            || !bins[attack.saturating_sub(8)..attack]
                .windows(LEVELS / 20)
                .any(|run| run.iter().all(|&v| v <= valley))
        {
            continue;
        }
        // Keep some natural breath on both sides. Stay strictly inside the
        // word gap even when the acoustic attack occurs after the CTC start.
        let guard = settings.keep.max(0.08);
        let cut = (fade + guard, (rise - guard).min(b - 0.03));
        if cut.1 - cut.0 >= 0.1 {
            cuts.push(cut);
        }
    }
}

/// Adjust previously accepted spans only. Do not promote a short pause
/// past the user's threshold just because its safety padding shrank.
pub(super) fn trim_padding(
    sound: &Sound,
    level: Option<i8>,
    said: &Said,
    settings: &Pauses,
    (from, to): (f64, f64),
    cuts: &mut Vec<(f64, f64)>,
) {
    if said.exact || cuts.is_empty() {
        return;
    }
    let Some(level) = level else {
        return;
    };
    let floor = level.saturating_sub(12).min(-36);
    // Native padding is deliberately generous. Reclaim only contiguous
    // room tone on the edges of an already confirmed cut. Stop at any
    // token, the clip edge or a sound above the noise threshold. The native
    // planner will still round inwards and protect overlapping clips.
    for (start, end) in cuts.iter_mut() {
        let original_start = *start;
        let next = said.words.partition_point(|w| w.end <= *start);
        let Some(right) = said
            .words
            .get(next)
            .filter(|w| w.start >= *end && w.start < to)
        else {
            continue;
        };
        let left = next
            .checked_sub(1)
            .map(|j| said.words[j].end)
            .unwrap_or(from);
        if left > *start || right.start - left.max(from) < settings.shortest {
            continue;
        }
        // Leave at least a bin before the next attack, and two after a fading vowel.
        let guard = 0.01;
        let quiet = |v: &&i8| **v <= floor;
        let head = sound
            .levels_in(left.max(from).max(*start - 0.18), *start)
            .iter()
            .rev()
            .take_while(quiet)
            .count();
        let tail = sound
            .levels_in(*end, right.start.min(*end + 0.18))
            .iter()
            .take_while(quiet)
            .count();
        let extra = |bins: usize| (bins as f64 / LEVELS as f64 - guard).max(0.);
        *start = (*start - extra(head.saturating_sub(1))).max(from).max(left);
        *end = (*end + extra(tail)).min(right.start).min(to);

        // A VAD boundary is a veto even when no sustained attack follows.
        // Do not consume the user-specified breath on either side of speech.
        let i = sound.speech.partition_point(|&(_, e)| e <= original_start);
        if let Some(&(_, offset)) = i.checked_sub(1).and_then(|j| sound.speech.get(j)) {
            *start = start.max(offset + settings.keep);
        }
        if let Some(&(onset, _)) = sound.speech.get(i) {
            *end = end.min(onset - settings.keep);
        }
    }
    cuts.retain(|(start, end)| start < end);
}

// CTC boundaries can sit in the leading blank or just before the final
// vowel decays. Prefer a quiet frame on either side, never exceeding the
// range the native edit planner has already approved.
fn retake_edges(doc: &Model, facts: &Facts, first: &Piece, last: &Piece) -> Option<(Tick, Tick)> {
    let (Piece::Said(a), Piece::Said(b)) = (first, last) else {
        return None;
    };
    let (What::Word(i), What::Word(j)) = (a.spot.what, b.spot.what) else {
        return None;
    };
    if a.spot.clip != b.spot.clip {
        return None;
    }
    let item = doc.items.get(a.spot.clip)?;
    let cut = concat_footage::edits::cut_of(item)?;
    let known = facts.get(&(cut.media, cut.stream))?;
    let said = known.said.as_ref().filter(|s| !s.exact)?;
    let start = said.words.get(i)?.start;
    let end = said.words.get(j)?.end;
    let sound = &known.sound;
    let quiet = |bin: &i8| *bin <= -40;
    let prefix = sound
        .levels_in(start, (start + 0.10).min(said.words[i].end))
        .iter()
        .take_while(|v| quiet(v))
        .count();
    let tail = sound
        .levels_in(end, end + 0.12)
        .windows(3)
        .position(|run| run.iter().all(quiet))
        .unwrap_or(0);
    let from = start + prefix as f64 / LEVELS as f64;
    let to = end + tail.saturating_sub(1) as f64 / LEVELS as f64;
    concat_doc::commands::plays(item, doc_view::tick(from), doc_view::tick(to))
}

/// Leave breath padding next to each unchecked pause as well as the
/// protected pause itself. Retake timing can refine this margin, but can
/// never move a cut into a pause. Selection size and hints are immaterial.
pub(super) fn protect_adjacent_pauses(
    doc: &Model,
    facts: &Facts,
    rows: &[Row],
    chosen: impl Fn(Place) -> bool,
    protected: &mut Vec<(Tick, Tick)>,
) {
    let Some(seq) = doc_view::showing(doc).and_then(|s| doc.sequences.get(s)) else {
        return;
    };
    let rate = seq.frame.rate;
    let pause = |idx: usize| match rows.get(idx)?.pieces.as_slice() {
        [Piece::Pause(span)] if !chosen((idx, 0)) => Some(*span),
        _ => None,
    };
    for (i, row) in rows.iter().enumerate() {
        let (Some(first @ Piece::Said(_)), Some(last)) = (row.pieces.first(), row.pieces.last())
        else {
            continue;
        };
        let left = i.checked_sub(1).and_then(pause).filter(|_| chosen((i, 0)));
        let right = pause(i + 1).filter(|_| chosen((i, row.pieces.len() - 1)));
        if left.is_none() && right.is_none() {
            continue;
        }
        let (a, b) = if row.suggestion() == Some(Kind::Repeat) {
            retake_edges(doc, facts, first, last).unwrap_or((first.from(), last.to()))
        } else {
            (first.from(), last.to())
        };
        if let Some((_, end)) = left
            && let Some(start) = rate.snap(a, concat_doc::Snap::Floor)
        {
            protected.push((end, start));
        }
        if let Some((start, _)) = right
            && let Some(end) = rate.snap(b, concat_doc::Snap::Ceil)
        {
            protected.push((end, start));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn word(start: f64, end: f64) -> Word {
        Word {
            start,
            end,
            text: "说".into(),
            confidence: 0.9,
            keyword: false,
        }
    }
    #[test]
    fn timestamps_round_once_and_carry_across_boundaries() {
        for (time, expected) in [
            (-1., "00:00.00"),
            (11.12, "00:11.12"),
            (11.82, "00:11.82"),
            (59.994, "00:59.99"),
            (59.995, "01:00.00"),
            (3599.999, "1:00:00.00"),
            (36000.005, "10:00:00.01"),
        ] {
            assert_eq!(timestamp(doc_view::tick(time)), expected);
        }
    }

    #[test]
    fn silence_or_one_loud_sample_does_not_extend_a_long_syllable() {
        let mut sound = Sound {
            levels: vec![-65; 100],
            ..Default::default()
        };
        sound.levels[99] = -18;
        assert!(!voiced_tail(&sound, 1.0, -36));
        sound.levels[94..].fill(-24);
        assert!(voiced_tail(&sound, 1.0, -36));
        assert!(!voiced_tail(&sound, 1.5, -36));
    }

    #[test]
    fn visual_tail_is_bounded_and_leaves_long_tokens_alone() {
        assert_eq!(reading_tail(0.2, 18.75 - 18.39), 0.0);
        assert_eq!(reading_tail(0.06, 0.18), 0.06);
        assert_eq!(reading_tail(1.2, 0.24), 0.18);
        assert_eq!(reading_tail(0.4, 0.48), 0.0);
        assert_eq!(reading_tail(-0.1, 0.2), 0.0);
    }

    #[test]
    fn joined_sentence_breath_keeps_both_attacks_and_rejects_uncertain_gaps() {
        let mut sound = Sound {
            seconds: 2.,
            levels: vec![-23; 200],
            speech: vec![(0., 2.)],
        };
        sound.levels[58..95].fill(-46);
        sound.levels[87..95].fill(-65);
        let mut said = Said {
            words: vec![word(0.2, 0.5), word(0.86, 1.3)],
            ..Default::default()
        };
        said.words[0].text.push('。');
        let mut settings = TranscriptPane::default().settings;
        let run = |s: &Sound, w: &Said, cfg: &Pauses, range| {
            let mut cuts = vec![];
            sentence_breaths(s, s.speech_level(), w, cfg, range, &mut cuts);
            cuts
        };
        let range = (0., 2.);
        let cuts = run(&sound, &said, &settings, range);
        assert_eq!(cuts.len(), 1);
        assert!(cuts[0].0 >= 0.69 && cuts[0].1 <= 0.84);
        assert!(run(&sound, &said, &settings, (0., 0.94)).is_empty());
        settings.shortest = 0.5;
        assert!(run(&sound, &said, &settings, range).is_empty());
        settings.shortest = 0.4;
        // Low but sustained speech should not qualify as a clean valley.
        sound.levels[87..95].fill(-51);
        assert!(run(&sound, &said, &settings, range).is_empty());
        sound.levels[87..95].fill(-65);
        sound.levels[74] = -30;
        assert!(run(&sound, &said, &settings, range).is_empty());
        sound.levels[74] = -46;
        said.exact = true;
        assert!(run(&sound, &said, &settings, range).is_empty());
        said.exact = false;
        said.words[1].confidence = 0.5;
        assert!(run(&sound, &said, &settings, range).is_empty());
        said.words[1].confidence = 0.9;
        said.words[0].text.pop();
        assert!(run(&sound, &said, &settings, range).is_empty());
    }

    #[test]
    fn quiet_word_gap_needs_acoustic_and_vad_confirmation() {
        let mut sound = Sound {
            seconds: 2.,
            levels: vec![-20; 200],
            speech: vec![(0., 0.75), (1.05, 2.)],
        };
        let mut said = Said {
            words: vec![word(0.2, 0.5), word(1.2, 1.5)],
            ..Default::default()
        };
        let run = |s: &Sound, w: &Said| {
            let mut cuts = vec![];
            pauses(
                s,
                s.speech_level(),
                w,
                &TranscriptPane::default().settings,
                (0., 2.),
                &mut cuts,
            );
            cuts
        };
        assert!(run(&sound, &said).is_empty());
        sound.levels[50..120].fill(-60);
        // The only VAD gap is 300 ms, shorter than the user's threshold.
        assert!(run(&sound, &said).is_empty());
        sound.speech = vec![(0., 0.6), (1.12, 2.)];
        for level in [-40, -50, -60] {
            sound.levels[50..120].fill(level);
            let cuts = run(&sound, &said);
            assert_eq!(cuts.len(), 1);
            let (a, b) = cuts[0];
            assert!(a >= 0.6 + 0.12 && b <= 1.12 - 0.12 && a < b);
        }
        let mut clipped = vec![(0.45, 1.05)];
        pauses(
            &sound,
            sound.speech_level(),
            &said,
            &TranscriptPane::default().settings,
            (0., 2.),
            &mut clipped,
        );
        assert_eq!(clipped, run(&sound, &said));
        said.exact = true;
        assert!(run(&sound, &said).is_empty());
        said.exact = false;
        sound.speech = vec![(0., 2.)];
        assert!(run(&sound, &said).is_empty());
    }

    #[test]
    fn short_consonant_can_be_confirmed_across_a_token_boundary() {
        let mut s = Sound {
            levels: vec![-70; 100],
            ..Default::default()
        };
        s.levels[16..26].fill(-19);
        let at = onset(&s, &word(0., 0.18), -35);
        assert!((0.15..0.18).contains(&at));
        assert_eq!(onset(&s, &word(0., 0.16), -35), 0.);
    }

    #[test]
    fn padding_only_shrinks_in_verified_quiet_inside_the_clip() {
        let mut sound = Sound {
            seconds: 2.,
            levels: vec![-70; 200],
            speech: vec![(0.6, 1.)],
        };
        sound.levels[54..90].fill(-19);
        let said = Said {
            words: vec![word(0.6, 0.9)],
            ..Default::default()
        };
        let mut cuts = vec![(0.1, 0.42)];
        trim_padding(
            &sound,
            sound.speech_level(),
            &said,
            &TranscriptPane::default().settings,
            (0.1, 1.0),
            &mut cuts,
        );
        assert_eq!(cuts[0].0, 0.1);
        assert!((cuts[0].1 - 0.48).abs() < 1e-6);
    }

    #[test]
    fn padding_stops_before_an_untranscribed_second_voice() {
        let mut sound = Sound {
            seconds: 2.,
            levels: vec![-25; 200],
            speech: vec![(0., 0.5), (0.92, 2.)],
        };
        sound.levels[50..97].fill(-70);
        sound.levels[97..125].fill(-34);
        let said = Said {
            words: vec![word(0.1, 0.5), word(1.4, 1.7)],
            ..Default::default()
        };
        let end = |s: &Sound| {
            let mut cuts = vec![(0.6, 0.9)];
            trim_padding(
                s,
                s.speech_level(),
                &said,
                &Pauses::default(),
                (0., 2.),
                &mut cuts,
            );
            cuts[0].1
        };
        assert!((end(&sound) - 0.8).abs() < 1e-6);
        // Do not expand into a quiet voice even without a sustained rise.
        sound.levels[98..125].fill(-70);
        assert!((end(&sound) - 0.8).abs() < 1e-6);
    }

    #[test]
    fn onset_is_bounded_and_ignores_isolated_transients() {
        let mut s = Sound {
            levels: vec![-70; 100],
            ..Default::default()
        };
        s.levels[2] = -10;
        assert_eq!(onset(&s, &word(0., 0.3), -35), 0.);
        s.levels[10..16].fill(-23);
        let at = onset(&s, &word(0., 0.3), -35);
        assert!((0.10..0.15).contains(&at));
    }
}
