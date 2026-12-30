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

/// Imported bilingual captions can be independent title items. Require a
/// matching text and time on a caption lane before following its translation.
/// Never opt another overlay, or a sequence with linkage off, into the edit.
pub(super) fn matching_captions(
    doc: &Model,
    rows: &[Row],
    checked: &BTreeSet<usize>,
) -> Vec<ItemId> {
    let Some(sequence) = doc_view::showing(doc) else {
        return vec![];
    };
    if !doc.sequences.get(sequence).is_some_and(|s| s.linkage) {
        return vec![];
    }
    let mut matches = BTreeSet::new();
    for row in checked
        .iter()
        .filter_map(|&i| rows.get(i))
        .filter(|r| r.suggestion().is_some())
    {
        let text = plain(&row.text());
        let from = row.pieces[0].from();
        let to = row.pieces.last().unwrap().to();
        let mut paired = BTreeMap::<_, Vec<ItemId>>::new();
        let mut confirmed = BTreeSet::new();
        for (lane, _) in doc.lanes.index().of(sequence) {
            if !doc.lanes.get(lane).is_some_and(|l| l.captions.is_some()) {
                continue;
            }
            for (id, start, end) in doc.items.index().overlapping(lane, from, to) {
                if (doc_view::secs(start) - doc_view::secs(from)).abs() > 0.25
                    || (doc_view::secs(end) - doc_view::secs(to)).abs() > 0.25
                {
                    continue;
                }
                let Some(title) = doc.items.get(id).and_then(|item| doc_view::title(item)) else {
                    continue;
                };
                if plain(&sentences::simplify_chinese(&title.content)) == text {
                    confirmed.insert((start, end));
                }
                paired.entry((start, end)).or_default().push(id);
            }
        }
        for key in confirmed {
            matches.extend(paired.remove(&key).unwrap_or_default());
        }
    }
    matches.into_iter().collect()
}
