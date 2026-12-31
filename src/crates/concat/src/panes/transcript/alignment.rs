// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Jareer Abdullah and Concat contributors

//! Corroborate approximate word timings with both the audio and timed captions.
//! Only a working copy of the transcript changes. Never write to the ASR cache.
use super::sentences::Hint;
use super::*;

fn repeated(words: &[Word], speech: &[(f64, f64)], i: usize) -> Option<(f64, f64)> {
    let [a, b, next] = words.get(i..i + 3)? else {
        return None;
    };
    if a.text != b.text
        || b.text.chars().count() < 2
        || b.confidence >= 0.7
        || b.start - a.end > 0.1
        || next.start - b.end < 1.0
    {
        return None;
    }
    let n = speech.partition_point(|&(_, end)| end <= a.start);
    let &(start, end) = speech.get(n)?;
    let &(from, mut to) = speech.get(n + 1)?;
    // The recognizer packed two repetitions into one utterance. There must
    // be an unclaimed second utterance, isolated from the following word.
    if start > a.start + 0.25
        || (end - b.end).abs() > 0.15
        || !(0.28..=1.0).contains(&(from - end))
        || to > next.start - 0.25
    {
        return None;
    }
    for &(s, e) in &speech[n + 2..] {
        if s >= next.start - 0.1 {
            break;
        }
        if s - to > 0.45 || e > next.start - 0.25 {
            return None;
        }
        to = e;
    }
    (to - from >= 0.3).then_some((from, to))
}

/// Require matching repeated captions on the same clip, even when the audio
/// alone looks convincing. Recompute filler cuts against the revised times.
pub(super) fn aligned(
    doc: &Model,
    sequence: SequenceId,
    original: &Facts,
    hints: &[Hint],
    lang: Option<&str>,
    sensevoice: bool,
) -> Facts {
    let mut facts = original.clone();
    if !hints.windows(2).any(|pair| pair[0].text == pair[1].text) {
        return facts;
    }
    let clips = transcript::clips(doc, sequence);
    for &(id, source) in &clips {
        let Some(item) = doc.items.get(id) else {
            continue;
        };
        let Some(known) = facts.get_mut(&source) else {
            continue;
        };
        let Some(said) = known.said.as_mut() else {
            continue;
        };
        if said.exact {
            continue;
        }
        let Some((start, end)) = window(item) else {
            continue;
        };
        let mut changed = false;
        let first = said.words.partition_point(|w| w.start < start);
        let last = said.words.partition_point(|w| w.end <= end);
        for i in first..last.saturating_sub(2) {
            let Some((from, to)) = repeated(&said.words, &known.sound.speech, i) else {
                continue;
            };
            let timeline = |a, b| {
                concat_doc::commands::plays(
                    item,
                    Tick::from_display_seconds(a)?,
                    Tick::from_display_seconds(b)?,
                )
            };
            let a = &said.words[i];
            let Some((first, _)) = timeline(a.start, a.end) else {
                continue;
            };
            let Some((second, _)) = timeline(from, to) else {
                continue;
            };
            if clips.iter().any(|&(other, s)| {
                s == source
                    && other != id
                    && doc
                        .items
                        .get(other)
                        .and_then(|item| window(item))
                        .is_some_and(|(l, r)| l < to && r > a.start)
            }) {
                continue;
            }
            let token = plain(&sentences::simplify_chinese(&a.text));
            if token.chars().count() < 2
                || !hints.windows(2).any(|pair| {
                    pair[0].text == pair[1].text
                        && sentences::simplify_chinese(&pair[0].text).starts_with(&token)
                        && (doc_view::secs(pair[0].start) - doc_view::secs(first)).abs() < 0.3
                        && (doc_view::secs(pair[1].start) - doc_view::secs(second)).abs() < 0.3
                })
            {
                continue;
            }
            let w = &mut Arc::make_mut(said).words;
            w[i].end = w[i + 1].end;
            w[i + 1].start = from;
            w[i + 1].end = to;
            changed = true;
        }
        if changed {
            known.fillers = review_fillers(said, &known.sound, lang, sensevoice).into();
        }
    }
    facts
}

/// Smooth CTC quantization inside contiguous Han runs on the caption copy.
/// Never move a cut, a sentence onset, a hesitation or a manually aligned cue.
pub(super) fn caption_times(rows: &mut [Row]) {
    let syllable = |w: &Placed| {
        let mut chars = w.text.chars().filter(|c| c.is_alphanumeric());
        w.filler.is_none() && matches!(chars.next(), Some('一'..='鿿')) && chars.next().is_none()
    };
    for row in rows {
        let mut previous = None;
        for i in 1..row.pieces.len() {
            let (left, right) = row.pieces.split_at_mut(i);
            let (Piece::Said(a), Piece::Said(b)) = (&mut left[i - 1], &mut right[0]) else {
                continue;
            };
            let start = previous.unwrap_or(a.from);
            previous = Some(b.from);
            if a.to != b.from || !syllable(a) || !syllable(b) || a.spot.clip != b.spot.clip {
                continue;
            }
            let l = seconds(a.to - start);
            let r = seconds(b.to - b.from);
            if l.min(r) < 0.10 || l.max(r) > 0.46 {
                continue;
            }
            // Halfway towards even spacing, limited to one encoder frame.
            let mid =
                doc_view::tick(doc_view::secs(b.from) + ((r - l) * 0.25).clamp(-0.060, 0.060));
            if a.from < mid && mid < b.to {
                a.to = mid;
                b.from = mid;
            }
        }
        for piece in &mut row.pieces {
            if let Piece::Said(w) = piece
                && syllable(w)
            {
                let excess = seconds(w.to - w.from) - 0.30;
                if excess > 0.0 {
                    w.to = doc_view::tick(doc_view::secs(w.to) - (excess * 0.75).min(0.14));
                }
            }
        }
    }
}

/// Silence shown is a gap in matched speech. The cut remains bounded by VAD,
/// breath padding, other tracks and video frames.
pub(super) fn gap(hints: &[Hint], (from, to): (Tick, Tick)) -> Option<f64> {
    let index = hints.partition_point(|h| h.start <= from);
    let right = hints.get(index)?.start;
    let left = if index == 0 {
        Tick::ZERO
    } else {
        hints[index - 1].end
    };
    if left > from || right < to || seconds(from - left) > 0.45 || seconds(right - to) > 0.6 {
        return None;
    }
    Some(seconds(right - left))
}

/// Only invoke title proofreading on an already anchored, near-verbatim track.
/// Never extrapolate from a decorative title or translate across languages.
pub(super) fn proofread(doc: &Model, facts: &Facts, rows: &mut [Row], hints: &[Hint]) {
    if hints.len() < 4 {
        return;
    }
    let uncertain = |word: &Placed| {
        let transcript::What::Word(i) = word.spot.what else {
            return false;
        };
        doc.items
            .get(word.spot.clip)
            .and_then(|item| concat_footage::edits::cut_of(item))
            .and_then(|cut| facts.get(&(cut.media, cut.stream)))
            .and_then(|known| known.said.as_ref())
            .and_then(|said| said.words.get(i))
            .is_some_and(|w| w.confidence < 0.5)
    };
    let mut exact = 0;
    let mut spoken = 0;
    let mut candidates = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        if matches!(row.pieces.first(), Some(Piece::Pause(_))) {
            continue;
        }
        spoken += 1;
        let Ok(n) = hints.binary_search_by_key(&row.at, |h| h.start) else {
            continue;
        };
        let cue = &hints[n];
        let raw: String = row
            .pieces
            .iter()
            .filter_map(|p| match p {
                Piece::Said(w) => Some(plain(&w.text)),
                _ => None,
            })
            .collect();
        if raw == cue.text {
            exact += 1;
            continue;
        }
        if !cue.text.chars().all(|c| ('一'..='鿿').contains(&c)) || raw.chars().count() < 2 {
            continue;
        }
        let Some(Piece::Said(last)) = row.pieces.last() else {
            continue;
        };
        if (doc_view::secs(last.to) - doc_view::secs(cue.end)).abs() > 0.32 {
            continue;
        }
        let tail = cue
            .text
            .strip_prefix(&raw)
            .filter(|s| s.chars().count() == 1);
        if let Some(suffix) = tail {
            candidates.push((i, row.pieces.len() - 1, format!("{}{suffix}", last.text)));
        } else if let [.., Piece::Said(mid), Piece::Said(end)] = row.pieces.as_slice()
            && !end.text.is_empty()
            && !mid.text.is_empty()
            && let Some(prefix) = raw
                .strip_suffix(&plain(&end.text))
                .and_then(|s| s.strip_suffix(&plain(&mid.text)))
            && prefix.chars().count() >= 2
            && let Some(insert) = cue
                .text
                .strip_prefix(prefix)
                .and_then(|s| s.strip_suffix(&plain(&end.text)))
            && (1..=8).contains(&insert.chars().count())
            && !plain(&end.text).is_empty()
            && seconds(mid.to - mid.from) >= 0.45
            && uncertain(mid)
        {
            candidates.push((i, row.pieces.len() - 2, insert.to_owned()));
        }
    }
    if exact >= 4 && exact * 5 >= spoken * 4 {
        for (i, j, text) in candidates {
            if let Piece::Said(w) = &mut rows[i].pieces[j] {
                w.text = text;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_words_require_an_isolated_unclaimed_utterance() {
        let word = |start, end, text: &str| Word {
            start,
            end,
            text: text.into(),
            confidence: 0.5,
            keyword: false,
        };
        let words = [
            word(0., 0.5, "可以"),
            word(0.5, 1., "可以"),
            word(3., 3.5, "然后"),
        ];
        assert_eq!(
            repeated(&words, &[(0., 1.), (1.4, 2.5), (3., 3.5)], 0),
            Some((1.4, 2.5))
        );
        assert_eq!(repeated(&words, &[(0., 1.), (2.9, 3.5)], 0), None);
        assert_eq!(repeated(&words, &[(0., 1.), (1.4, 3.5)], 0), None);
    }
}
