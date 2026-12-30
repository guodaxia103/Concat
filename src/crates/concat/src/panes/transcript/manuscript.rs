// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Jareer Abdullah and Concat contributors

//! Publish a proofread transcript as ordinary, undoable Concat captions.
//! The source titles (including bilingual and animated layers) stay intact.
use super::*;
use concat_doc::model::{Color, LaneId, TimedWord, Title, WordLook, WordLooks};

fn emphasis() -> WordLook {
    WordLook {
        color: Some(Color::rgb(255, 222, 76)),
        font_weight: Some(800.0),
        ..Default::default()
    }
}

// A single visible lane with per-character timings can supply the reviewed
// text. Require the same word look AND a complete match to source boundaries
// before reading it back. Never modify or delete a lane based on this test.
pub(super) fn review_lane(doc: &Model, lane: LaneId) -> bool {
    doc.lanes
        .get(lane)
        .and_then(|l| l.captions.as_ref())
        .and_then(|look| look.title.word_looks.as_ref())
        .is_some_and(|looks| looks.keyword == emphasis())
}

pub(super) fn restore(doc: &Model, seq: SequenceId, rows: &mut Vec<Row>) {
    let mut lanes = doc
        .lanes
        .index()
        .of(seq)
        .map(|(lane, _)| lane)
        .filter(|&lane| review_lane(doc, lane) && doc.lanes.get(lane).is_some_and(|l| l.visible));
    let Some(lane) = lanes.next() else { return };
    if lanes.next().is_some() {
        return;
    }
    let mut titles = BTreeMap::new();
    for (id, start, _) in doc.items.index().on_lane(lane) {
        let Some(title) = doc.items.get(id).and_then(|item| doc_view::title(item)) else {
            return;
        };
        if title.words.is_empty()
            || !title.words.iter().all(|w| w.to == w.from + 1)
            || titles.insert(start, title).is_some()
        {
            return;
        }
    }
    if titles.is_empty() {
        return;
    }
    // Manually splitting one ASR token creates a cue inside its time
    // interval. Reconstruct the partial spots on reopen and on undo/redo.
    let mut interior: BTreeSet<_> = titles.keys().copied().collect();
    for row in rows.iter() {
        interior.remove(&row.at);
        for part in &row.pieces {
            interior.remove(&part.from());
        }
    }
    let mut rebuilt: Vec<Row> = Vec::new();
    for row in rows.iter() {
        if row.text().is_empty() {
            rebuilt.push(row.clone());
            continue;
        }
        for (pos, part) in row.pieces.iter().enumerate() {
            let start = if pos == 0 { row.at } else { part.from() };
            if titles.contains_key(&start) {
                rebuilt.push(Row {
                    at: start,
                    pieces: Vec::new(),
                    marks: Default::default(),
                });
            }
            let Some(last) = rebuilt.last_mut() else {
                return;
            };
            if matches!(last.pieces.first(), Some(Piece::Pause(_))) {
                return;
            }
            let mut remainder = part.clone();
            if !interior.is_empty() && part.to() > start.max(part.from()) {
                use std::ops::Bound::Excluded;
                for &edge in interior.range((Excluded(start.max(part.from())), Excluded(part.to())))
                {
                    let Piece::Said(word) = &mut remainder else {
                        return;
                    };
                    let mut prefix = word.clone();
                    prefix.to = edge;
                    let Some(previous) = rebuilt.last_mut() else {
                        return;
                    };
                    // Use the saved prefix rather than rounding times back to
                    // characters. Preserve timings of the following words.
                    if let Some(tail) = titles
                        .get(&previous.at)
                        .and_then(|title| title.content.strip_prefix(&previous.text()))
                        .map(str::trim)
                        .filter(|tail| !tail.is_empty())
                        && let Some(rest) = word.text.trim().strip_prefix(tail)
                        && !rest.trim().is_empty()
                    {
                        prefix.text = tail.into();
                        word.text = rest.trim_start().into();
                    }
                    previous.pieces.push(Piece::Said(prefix));
                    word.from = edge;
                    rebuilt.push(Row {
                        at: edge,
                        pieces: Vec::new(),
                        marks: Default::default(),
                    });
                }
            }
            rebuilt.last_mut().unwrap().pieces.push(remainder);
        }
    }
    for row in &mut rebuilt {
        if matches!(row.pieces.first(), Some(Piece::Pause(_))) {
            continue;
        }
        let Some(title) = titles.remove(&row.at) else {
            return;
        };
        if row.text() != title.content {
            let Some(corrected) = row.corrected(&title.content) else {
                return;
            };
            *row = corrected;
        }
        row.marks = title
            .words
            .iter()
            .filter(|w| w.keyword)
            .map(|w| w.from as usize)
            .collect();
    }
    if titles.is_empty() {
        *rows = rebuilt
    }
}

fn cue(row: &Row, stop: Tick, aligned_end: Option<Tick>) -> Option<Cue> {
    let words = row.text();
    let Piece::Said(first) = row.pieces.first()? else {
        return None;
    };
    // Caption starts may be anchored later than the entire raw ASR word
    // (e.g. a 0.58–0.64s greeting shown at 0.80s). Respect the matching
    // timed caption and never let a replacement extend into the next row.
    let last = row.pieces.last()?;
    let raw_end = last.to();
    // After joining sentences the first hint may end before the final
    // word even starts. Keep the full spoken range in that case.
    let end = aligned_end
        .filter(|&end| end > row.at && end > last.from())
        .unwrap_or_else(|| {
            if raw_end > row.at {
                raw_end
            } else {
                row.at + TickDur::from_millis(300).unwrap()
            }
        })
        .min(stop);
    let len = (end - row.at).to_len()?;
    let duration = seconds(end - row.at);
    let mut times = Vec::new();
    let mut cursor = 0;
    for piece in &row.pieces {
        let Piece::Said(word) = piece else {
            return None;
        };
        let text = word.text.trim();
        if text.is_empty() {
            continue;
        }
        let start = words[cursor..].find(text)? + cursor;
        let first_char = words[..start].chars().count();
        cursor = start + text.len();
        let t0 = seconds(word.from - row.at).clamp(0.0, duration);
        let t1 = if cursor == words.len() {
            duration
        } else {
            seconds(word.to - row.at).clamp(t0, duration)
        };
        let count = text.chars().count();
        let at = |i: usize| t0 + (t1 - t0) * i as f64 / count as f64;
        for (i, ch) in text.chars().enumerate() {
            if ch.is_whitespace() {
                continue;
            }
            let from = (first_char + i) as u32;
            times.push(TimedWord {
                from,
                to: from + 1,
                start: at(i),
                end: at(i + 1),
                keyword: row.marks.contains(&(from as usize)),
            });
        }
    }
    Some(Cue {
        start: row.at,
        len,
        words,
        times,
        heard: Some(first.spot.clip),
    })
}

pub(super) fn publish(doc: &Model, seq: SequenceId, rows: &[Row]) -> Option<Command> {
    sync(doc, seq, &[], rows)
}

/// Change just the affected cues, keeping the lane, other clips and their styling.
/// Require the old manuscript to match all titles before touching any of them.
/// A hand made, translated, mixed or animated track must never be hidden.
pub(super) fn sync(
    doc: &Model,
    seq: SequenceId,
    previous: &[Row],
    rows: &[Row],
) -> Option<Command> {
    let mut commands = Vec::new();
    let mut target = None;
    let mut existing = BTreeMap::new();
    let old: BTreeMap<_, _> = previous
        .iter()
        .filter(|r| !r.text().is_empty())
        .map(|r| (r.at, r))
        .collect();
    for (lane, _) in doc.lanes.index().of(seq) {
        let l = doc.lanes.get(lane)?;
        if !l.visible || l.captions.is_none() || doc.items.index().on_lane(lane).next().is_none() {
            continue;
        }
        if target.is_some() || !review_lane(doc, lane) {
            return None;
        }
        target = Some(lane);
        for (id, start, _) in doc.items.index().on_lane(lane) {
            let title = doc_view::title(doc.items.get(id)?)?;
            let before = old.get(&start)?;
            if title.content != before.text()
                || title.words.is_empty()
                || title.words.iter().any(|w| {
                    w.to != w.from + 1 || w.keyword != before.marks.contains(&(w.from as usize))
                })
                || existing.insert(start, id).is_some()
            {
                return None;
            }
        }
        if existing.len() != old.len() {
            return None;
        }
    }
    // Leave room for a full spoken line on portrait canvases.
    let (width, height) = doc_view::frame_size(doc);
    let mut look = CaptionLook::of(
        &Title {
            font_size: (0.070 * f64::from(width) / f64::from(height.max(1))).clamp(0.032, 0.055),
            stroke_width: 0.002,
            ..Default::default()
        },
        0.30,
    );
    look.title.max_width = 0.9;
    look.title.word_looks = Some(Box::new(WordLooks {
        keyword: emphasis(),
        ..Default::default()
    }));
    let mut spoken = rows.iter().filter(|r| !r.text().is_empty()).peekable();
    let mut cues = Vec::new();
    let end = doc_view::duration(doc);
    let hints = sentences::hints(doc, seq);
    let ends: BTreeMap<_, _> = hints.iter().map(|h| (h.start, h.end)).collect();
    while let Some(row) = spoken.next() {
        if existing.contains_key(&row.at) && old.get(&row.at).is_some_and(|&before| before == row) {
            existing.remove(&row.at);
            continue;
        }
        cues.push(cue(
            row,
            spoken.peek().map_or(end, |r| r.at),
            ends.get(&row.at).copied(),
        )?);
    }
    if cues.is_empty() {
        return None;
    }
    if !existing.is_empty() {
        commands.push(Command::RemoveClips {
            items: existing.into_values().collect(),
            ripple: false,
        });
    }
    commands.push(Command::PlaceCaptions {
        cues,
        look,
        lane: target,
    });
    Some(Command::Batch { commands })
}

/// Match a continuous script by monotone character alignment. Retain each
/// source sentence's time and reject unrelated scripts instead of shifting
/// every subsequent line after a missing word.
pub(super) fn align(rows: &[Row], script: &str) -> Option<Vec<Row>> {
    let input: Vec<char> = script.trim().chars().take(5001).collect();
    if input.is_empty() || input.len() > 5000 {
        return None;
    }
    let mut source = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        source.extend(plain(&row.text()).chars().map(|c| (c, i)));
        if source.len() > 6000 {
            return None;
        }
    }
    let target: Vec<_> = input
        .iter()
        .enumerate()
        .filter(|(_, c)| c.is_alphanumeric())
        .flat_map(|(i, c)| c.to_lowercase().map(move |ch| (ch, i)))
        .collect();
    if source.is_empty() || target.is_empty() || target.len() > 6000 {
        return None;
    }
    let cols = target.len() + 1;
    let mut grid = vec![0u16; (source.len() + 1) * cols];
    for (i, (a, _)) in source.iter().enumerate() {
        let (earlier, current) = grid.split_at_mut((i + 1) * cols);
        let previous = &earlier[i * cols..];
        for (j, (b, _)) in target.iter().enumerate() {
            current[j + 1] = if a == b {
                previous[j] + 1
            } else {
                current[j].max(previous[j + 1])
            };
        }
    }
    let (mut i, mut j) = (source.len(), target.len());
    if usize::from(grid[i * cols + j]) * 10 < i.max(j) * 7 {
        return None;
    }
    let mut anchors = BTreeMap::new();
    while i > 0 && j > 0 {
        if source[i - 1].0 == target[j - 1].0 {
            anchors.insert(source[i - 1].1, (i - 1, j - 1));
            i -= 1;
            j -= 1;
        } else if grid[(i - 1) * cols + j] >= grid[i * cols + j - 1] {
            i -= 1
        } else {
            j -= 1
        }
    }
    let mut out = rows.to_vec();
    let mut right = input.len();
    for (k, row) in out.iter_mut().enumerate().rev() {
        if row.text().is_empty() {
            continue;
        }
        let &(i, j) = anchors.get(&k)?;
        let leading = i - source.partition_point(|(_, line)| *line < k);
        let left = if source[0].1 == k {
            0
        } else {
            target[j.saturating_sub(leading)].1
        };
        if left >= right {
            return None;
        }
        let part: String = input[left..right].iter().collect();
        let part = part.trim();
        if part != row.text() {
            *row = row.corrected(part)?
        }
        right = left;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joining_preserves_the_last_word_but_never_overlaps_the_next_cue() {
        let rows = super::super::tests::rows();
        let row = &rows[3];
        let at = |s| Tick::from_display_seconds(s).unwrap();
        let full = cue(row, at(7.0), Some(at(5.5))).unwrap();
        assert_eq!(full.start + full.len, at(6.4));
        let clipped = cue(row, at(6.2), Some(at(5.5))).unwrap();
        assert_eq!(clipped.start + clipped.len, at(6.2));
    }
}
