// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Concat contributors

//! Review suggestions never imply a cut. Keep original spots for the edit plan.
use super::*;

fn candidate(piece: &Piece) -> Option<Kind> {
    match piece {
        Piece::Said(w) if !w.text.trim().is_empty() => w.filler.filter(|k| *k != Kind::Phrase),
        _ => None,
    }
}

impl Row {
    pub(crate) fn suggestion(&self) -> Option<Kind> {
        let mut kind = Kind::Hesitation;
        if self.pieces.is_empty() {
            return None;
        }
        for piece in &self.pieces {
            if candidate(piece)? == Kind::Repeat {
                kind = Kind::Repeat;
            }
        }
        Some(kind)
    }

    pub(super) fn invalid(&self) -> bool {
        matches!(self.pieces.as_slice(), [Piece::Pause(_)]) || self.suggestion().is_some()
    }
}

/// Separate a filler from the useful words in its sentence. A false start and
/// its trailing hesitation form one choice. Never split a zero-length boundary.
pub(super) fn isolate(rows: &mut Vec<Row>) {
    let mut out = Vec::with_capacity(rows.len());
    for mut row in rows.drain(..) {
        while let Some(i) = row
            .pieces
            .windows(2)
            .position(|p| candidate(&p[0]).is_some() != candidate(&p[1]).is_some())
        {
            let Some(mut halves) = row.split(i + 1) else {
                break;
            };
            row = halves.pop().unwrap();
            out.extend(halves);
        }
        out.push(row);
    }
    *rows = out;
}

/// The recognizer can mark every attempt before a longer take sharing
/// the same prefix. For identical complete attempts keep the last one;
/// pauses remain independent choices and a clip boundary ends the run.
pub(super) fn keep_last_attempt(rows: &mut [Row]) {
    let mut group = None;
    let mut preserve = BTreeSet::new();
    for (i, row) in rows.iter().enumerate() {
        let Some(Piece::Said(first)) = row.pieces.first() else {
            continue;
        };
        if row.suggestion() != Some(Kind::Repeat) {
            group = None;
            continue;
        }
        let key = (first.spot.clip, plain(&row.text()));
        if let Some((previous, index)) = &group
            && previous == &key
            && !key.1.is_empty()
        {
            preserve.remove(index);
            preserve.insert(i);
        }
        group = Some((key, i));
    }
    for i in preserve {
        for piece in &mut rows[i].pieces {
            if let Piece::Said(w) = piece {
                w.filler = None;
            }
        }
    }
}

/// The file-level recognizer may have heard the retake outside the trimmed clip.
/// Only offer removal if a matching continuation is still present on this clip.
pub(super) fn visible_repeats(lines: &mut [Line]) {
    let mut words: Vec<_> = lines.iter_mut().flat_map(|l| &mut l.words).collect();
    let mut i = 0;
    while i < words.len() {
        if words[i].filler != Some(Kind::Repeat) {
            i += 1;
            continue;
        }
        let clip = words[i].spot.clip;
        let start = i;
        while i < words.len() && words[i].spot.clip == clip && words[i].filler == Some(Kind::Repeat)
        {
            i += 1;
        }
        let next = words[i..]
            .iter()
            .take_while(|w| w.spot.clip == clip)
            .skip_while(|w| w.filler == Some(Kind::Hesitation))
            .take(i - start);
        if !next
            .map(|w| plain(&w.text))
            .eq(words[start..i].iter().map(|w| plain(&w.text)))
        {
            for w in &mut words[start..i] {
                w.filler = None;
            }
        }
    }
}

// A full repeated answer can be deliberate even with a hesitation. Require
// a visible continuation of the second take, in the same speech interval.
fn continued_take(known: &Known, words: &[&Placed]) -> bool {
    let Some(said) = &known.said else {
        return false;
    };
    let Some((next, takes)) = words.split_last() else {
        return false;
    };
    let Some((first, last)) = takes.first().zip(takes.last()) else {
        return false;
    };
    let transcript::What::Word(start) = first.spot.what else {
        return false;
    };
    if last
        .text
        .trim_end()
        .ends_with(['。', '！', '？', '；', '!', '?', '.', ';'])
        || next.text.trim().is_empty()
    {
        return false;
    }
    let Some(source) = said.words.get(start..start + words.len()) else {
        return false;
    };
    let i = known
        .sound
        .speech
        .partition_point(|&(_, end)| end <= source[0].start);
    let Some(&(from, to)) = known.sound.speech.get(i) else {
        return false;
    };
    words
        .iter()
        .zip(source)
        .enumerate()
        .all(|(i, (placed, word))| {
            placed.spot.clip == first.spot.clip
                && placed.spot.what == transcript::What::Word(start + i)
                && (0.85..=1.).contains(&word.confidence)
                && (from..to).contains(&((word.start + word.end) * 0.5))
        })
}

/// Keep ambiguous repetitions available for manual review.
pub(super) fn review_repeats(
    doc: &Model,
    facts: &Facts,
    lines: &[Line],
) -> BTreeSet<transcript::Spot> {
    let mut review = BTreeSet::new();
    let words: Vec<_> = lines.iter().flat_map(|l| &l.words).collect();
    let mut i = 0;
    while i < words.len() {
        if words[i].filler != Some(Kind::Repeat) {
            i += 1;
            continue;
        }
        let clip = words[i].spot.clip;
        let start = i;
        while i < words.len() && words[i].spot.clip == clip && words[i].filler == Some(Kind::Repeat)
        {
            i += 1;
        }
        let end = i;
        while i < words.len()
            && words[i].spot.clip == clip
            && words[i].filler == Some(Kind::Hesitation)
        {
            i += 1;
        }
        let known = doc
            .items
            .get(clip)
            .and_then(|item| concat_footage::edits::cut_of(item))
            .and_then(|cut| facts.get(&(cut.media, cut.stream)));
        if i == end
            || !known
                .zip(words.get(start..=i + (end - start)))
                .is_some_and(|(known, words)| continued_take(known, words))
        {
            review.extend(words[start..i].iter().map(|w| w.spot));
        }
    }
    review
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panes::transcript::{cut_tests::speech_facts, tests::word};

    #[test]
    fn an_answer_or_a_new_speech_interval_is_not_a_continuation() {
        let mut known = speech_facts(&[1., 1.5, 2., 2.5]);
        let first = word(0, 1., "收到");
        let hesitation = word(1, 1.5, "嗯");
        let answer = word(2, 2., "收到。");
        let prefix = word(2, 2., "收到");
        let next = word(3, 2.5, "通知");
        let complete = [&first, &hesitation, &answer, &next];
        let continued = [&first, &hesitation, &prefix, &next];
        assert!(!continued_take(&known, &complete));
        assert!(continued_take(&known, &continued));
        Arc::make_mut(&mut known.sound).speech = vec![(0., 1.9), (2., 10.)];
        assert!(!continued_take(&known, &continued));
    }
}
