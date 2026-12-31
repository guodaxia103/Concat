// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Jareer Abdullah and Concat contributors

//! Publish a proofread transcript as ordinary, undoable Concat captions.
//! The source titles (including bilingual and animated layers) stay intact.
use super::*;
use concat_doc::commands::{CaptionEdit, ItemPatch};
use concat_doc::model::{Color, LaneId, TimedWord, Title, WordLook, WordLooks};

fn emphasis() -> WordLook {
    WordLook {
        color: Some(Color::rgb(255, 222, 76)),
        font_weight: Some(800.0),
        ..Default::default()
    }
}

// A style can be copied or changed. Reuse only an unambiguous caption
// lane with complete character timings and live source bindings.
pub(crate) fn review_lane(doc: &Model, lane: LaneId) -> bool {
    let Some(track) = doc.lanes.get(lane) else {
        return false;
    };
    if !track.visible
        || track.captions.is_none()
        || doc.lanes.index().of(track.sequence).any(|(id, _)| {
            id != lane
                && doc
                    .lanes
                    .get(id)
                    .is_some_and(|l| l.visible && l.captions.is_some())
                && doc.items.index().on_lane(id).next().is_some()
        })
    {
        return false;
    }
    let mut items = doc.items.index().on_lane(lane).peekable();
    items.peek().is_some()
        && items.all(|(id, start, end)| {
            let Some(item) = doc.items.get(id).filter(|item| doc.is_caption(item)) else {
                return false;
            };
            let (Some(title), Some(heard)) = (doc_view::title(item), item.heard) else {
                return false;
            };
            let Some(clip) = doc.items.get(heard.clip) else {
                return false;
            };
            concat_doc::commands::plays(clip, heard.from, heard.to) == Some((start, end))
                && !title.words.is_empty()
                && title
                    .content
                    .chars()
                    .enumerate()
                    .filter(|(_, ch)| !ch.is_whitespace())
                    .map(|(i, _)| (i as u32, i as u32 + 1))
                    .eq(title.words.iter().map(|w| (w.from, w.to)))
        })
}

pub(super) fn restore(doc: &Model, seq: SequenceId, rows: &mut Vec<Row>) {
    let Some((lane, _)) = doc
        .lanes
        .index()
        .of(seq)
        .find(|(lane, _)| review_lane(doc, *lane))
    else {
        return;
    };
    let mut titles = BTreeMap::new();
    for (id, start, end) in doc.items.index().on_lane(lane) {
        let Some(item) = doc.items.get(id) else {
            return;
        };
        let (Some(title), Some(heard)) = (doc_view::title(item), item.heard) else {
            return;
        };
        if titles.insert(start, (end, heard.clip, title)).is_some() {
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
            let mut start = if pos == 0 { row.at } else { part.from() };
            // A missing cue is not a merge. A merged cue extends over the
            // following words on the same clip. Keep uncovered speech in
            // its own source row, even inside one continuous ASR sentence.
            let Piece::Said(word) = part else { return };
            // Reflow can put an old caption onset inside a word that is no
            // longer first on its line. If the saved cue starts with the
            // complete token, move the row anchor, never split the audio.
            if !interior.is_empty() && !titles.contains_key(&start) && word.from < word.to {
                use std::ops::Bound::Excluded;
                if let Some(&edge) = interior
                    .range((Excluded(word.from), Excluded(word.to)))
                    .next()
                    && let Some((_, clip, title)) = titles.get(&edge)
                    && *clip == word.spot.clip
                {
                    let key = |text: &str| plain(&sentences::simplify_chinese(text));
                    let token = key(&word.text);
                    if !token.is_empty() && key(&title.content).starts_with(&token) {
                        start = edge;
                        interior.remove(&edge);
                    }
                }
            }
            let previous = rebuilt.last().and_then(|last| titles.get(&last.at));
            let new_row = match previous {
                Some(&(end, clip, _)) => word.from >= end || word.spot.clip != clip,
                None => pos == 0,
            };
            if titles.contains_key(&start) || new_row {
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
                        .and_then(|(_, _, title)| title.content.strip_prefix(&previous.text()))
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
        let Some((end, clip, title)) = titles.remove(&row.at) else {
            continue;
        };
        if !row
            .pieces
            .iter()
            .all(|part| matches!(part, Piece::Said(w) if w.spot.clip == clip && w.from < end))
        {
            return;
        }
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
    for (index, piece) in row.pieces.iter().enumerate() {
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
        let word_end = row.word_end(index);
        let t1 = if cursor == words.len() && word_end <= row.at {
            duration
        } else {
            seconds(word_end - row.at).clamp(t0, duration)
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
    // A late anchor or an early cue end may swallow entire ASR slots.
    // Give every visible character a window within the available phrase.
    if times.iter().any(|w| w.end <= w.start)
        || times.windows(2).any(|pair| pair[0].end > pair[1].start)
    {
        let count = times.len() as f64;
        for (index, word) in times.iter_mut().enumerate() {
            word.start = duration * index as f64 / count;
            word.end = duration * (index + 1) as f64 / count;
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

pub(super) fn publish(
    doc: &Model,
    seq: SequenceId,
    rows: &[Row],
    caption_ends: &BTreeMap<Tick, Tick>,
) -> Option<Command> {
    sync(doc, seq, &[], rows, caption_ends)
}

/// Change just the affected cues, keeping the lane, other clips and their styling.
/// Require the old manuscript to match all titles before touching any of them.
/// A hand made, translated, mixed or animated track must never be hidden.
pub(super) fn sync(
    doc: &Model,
    seq: SequenceId,
    previous: &[Row],
    rows: &[Row],
    caption_ends: &BTreeMap<Tick, Tick>,
) -> Option<Command> {
    let mut target = None;
    let mut existing = BTreeMap::new();
    let mut native_ends = BTreeMap::new();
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
        for (id, start, end) in doc.items.index().on_lane(lane) {
            native_ends.insert(start, end);
            let item = doc.items.get(id)?;
            let title = doc_view::title(item)?;
            let before = old.get(&start)?;
            let clip = item.heard?.clip;
            if title.content != before.text()
                || !before.pieces.iter().all(
                    |part| matches!(part, Piece::Said(w) if w.spot.clip == clip && w.from < end),
                )
                || title
                    .words
                    .iter()
                    .any(|w| w.keyword != before.marks.contains(&(w.from as usize)))
                || existing.insert(start, id).is_some()
            {
                return None;
            }
        }
        if existing.len() != old.len() {
            return None;
        }
    }
    // Portrait reference: 80 px type at 1080 wide, centred 480 px below
    // the midpoint of a 1920 px canvas. Scale in project units, never UI pixels.
    let (width, height) = doc_view::frame_size(doc);
    let mut look = CaptionLook::of(
        &Title {
            font_size: (80.0 / 1080.0 * f64::from(width) / f64::from(height.max(1)))
                .clamp(0.032, 0.055),
            stroke_width: 0.002,
            ..Default::default()
        },
        if width < height { 0.25 } else { 0.30 },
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
        let stop = spoken.peek().map_or(end, |r| r.at);
        // A split creates a new start, while a merge keeps the first one.
        // In both cases the last old cue before the next boundary owns
        // the tail. Read it from the committed lane, never the ASR cache.
        if target.is_some() {
            let (_, &tail) = native_ends.range(..stop).next_back()?;
            let until = tail.min(stop);
            if until <= row.at {
                return None;
            }
            cues.push(cue(row, until, Some(until))?);
        } else {
            let tail = caption_ends.get(&row.at).or_else(|| ends.get(&row.at));
            cues.push(cue(row, stop, tail.copied())?);
        }
    }
    if cues.is_empty() {
        return None;
    }
    if target.is_some() {
        return revise(doc, existing, &cues);
    }
    Some(Command::Batch {
        commands: vec![Command::PlaceCaptions {
            cues,
            look,
            lane: target,
        }],
    })
}

/// Group edits between unchanged starts. Never remove and place the same
/// caption again: doing so loses the selection, runs, transform and motion.
fn revise(doc: &Model, mut existing: BTreeMap<Tick, ItemId>, mut cues: &[Cue]) -> Option<Command> {
    let mut commands = Vec::new();
    while let Some(first) = cues.first() {
        let (start, item) = existing.pop_first()?;
        if start != first.start {
            return None;
        }
        let n = cues[1..]
            .iter()
            .position(|c| existing.contains_key(&c.start))
            .map_or(cues.len(), |i| i + 1);
        let (group, rest) = cues.split_at(n);
        cues = rest;
        let clip = doc.items.get(item)?;
        let mut title = doc_view::title(clip)?.clone();
        let mut motion = None;
        let merging = existing
            .first_key_value()
            .is_some_and(|(&at, _)| rest.first().is_none_or(|cue| at < cue.start));
        if merging {
            // A merge takes the first entrance and the last exit. Refuse
            // to discard conflicting per-clip looks or secondary effects.
            let mut base = clip.picture.clone();
            let mut exit = base.motion.exit.take();
            let enter = base.motion.enter.take();
            let mut tail = first.words.strip_prefix(&title.content)?;
            let mut edits = Vec::new();
            let mut following = doc
                .items
                .index()
                .on_lane(clip.lane)
                .skip_while(|(_, at, _)| *at <= start);
            let end = first.start + first.len;
            let mut until = clip.end()?;
            while until < end {
                let (_, other) = existing.pop_first()?;
                let next = doc.items.get(other)?;
                let then = doc_view::title(next)?;
                let mut picture = next.picture.clone();
                let next_exit = picture.motion.exit.take();
                let next_enter = picture.motion.enter.take();
                if n != 1
                    || following.next()?.0 != other
                    || next.heard?.clip != clip.heard?.clip
                    || picture != base
                    || (next_enter.is_some() && next_enter != enter)
                    || (exit.is_some() && exit != next_exit)
                    || CaptionLook::of(&title, 0.0) != CaptionLook::of(then, 0.0)
                    || !next.effects.is_empty()
                    || !next.filters.is_empty()
                    || !next.masks.is_empty()
                    || !next.markers.is_empty()
                    || next.cut_in.is_some()
                    || next.link.is_some()
                {
                    return None;
                }
                tail = tail.trim_start();
                let shift = (first.words.chars().count() - tail.chars().count()) as u32;
                tail = tail.strip_prefix(&then.content)?;
                title.runs.extend(then.runs.iter().cloned().map(|mut run| {
                    run.start += shift;
                    run.end += shift;
                    run
                }));
                until = next.end()?;
                exit = next_exit;
                edits.push(CaptionEdit::Merge { item });
            }
            if until != end || !tail.is_empty() || edits.is_empty() {
                return None;
            }
            title.content.clone_from(&first.words);
            title.runs = crate::presets::tidy_runs(title.runs, &title.content);
            title.words.clone_from(&first.times);
            base.motion.enter = enter;
            base.motion.exit = exit;
            motion = Some(base.motion);
            commands.push(Command::EditCaptions { edits });
        } else if n > 1 {
            // Cut from the right so each subsequent edit still addresses
            // the original item, even when shortening many lines at once.
            let mut remainder = title.content.as_str();
            let len = remainder.chars().count();
            let mut edits = Vec::new();
            let mut times = Vec::with_capacity(title.words.len());
            for (i, cue) in group.iter().enumerate() {
                let cut = (len - remainder.chars().count()) as u32;
                let shift = seconds(cue.start - first.start);
                times.extend(cue.times.iter().map(|word| TimedWord {
                    from: word.from + cut,
                    to: word.to + cut,
                    start: word.start + shift,
                    end: word.end + shift,
                    ..*word
                }));
                if i > 0 {
                    edits.push(CaptionEdit::SplitAt {
                        item,
                        at: cue.start,
                        cut,
                    });
                }
                remainder = remainder.strip_prefix(&cue.words)?.trim_start();
            }
            if !remainder.is_empty() {
                return None;
            }
            // SplitAt retains the original character times. Reconcile a
            // prior inspector edit with the preview before rebasing both halves.
            if title.words != times {
                title.words = times;
                commands.push(Command::UpdateClip {
                    item,
                    patch: ItemPatch {
                        title: Some(title),
                        ..Default::default()
                    },
                });
            }
            edits.reverse();
            commands.push(Command::EditCaptions { edits });
            continue;
        } else if title.content != first.words {
            crate::studio::set_words(&mut title, first.words.clone(), None);
            title.words.clone_from(&first.times);
        } else {
            for word in &mut title.words {
                word.keyword = first
                    .times
                    .binary_search_by_key(&word.from, |w| w.from)
                    .is_ok_and(|i| first.times[i].keyword);
            }
        }
        commands.push(Command::UpdateClip {
            item,
            patch: ItemPatch {
                title: Some(title),
                motion,
                ..Default::default()
            },
        });
    }
    if !existing.is_empty() {
        return None;
    }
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
        source.extend(search_key(&row.text()).chars().map(|c| (c, i)));
        if source.len() > 6000 {
            return None;
        }
    }
    let target: Vec<_> = sentences::simplify_chinese(script.trim())
        .chars()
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
pub(super) mod tests {
    use super::*;

    pub(crate) fn source_project() -> concat_doc::file::Opened {
        concat_doc::file::read(br#"{"concat-project":1,"mint":{"0":10},
          "view":{"showing":"tl1","tabs":["tl1"]},
          "media":{"m8":{"path":"source.mp4","name":"source.mp4","length":46530086400,
          "rate":{"num":30,"den":1},"size":{"width":1080,"height":1920},"has_sound":true}},
          "sequences":{"tl1":{"name":"test","frame":{"width":1080,"height":1920,"rate":{"num":30,"den":1}}}},
          "lanes":{"t2":{"sequence":"tl1","order":"i"}},
          "items":{"c9":{"lane":"t2","start":0,"len":46530086400,"content":{"media":{"media":"m8"}},"name":"source.mp4"}}}"#).unwrap()
    }

    pub(crate) fn reopen(doc: &Document<Model>) -> Document<Model> {
        concat_doc::file::read(concat_doc::file::write(doc).as_bytes())
            .unwrap()
            .document
    }

    pub(crate) fn source_row(doc: &Model, seq: SequenceId) -> Row {
        let mut row = super::super::tests::rows()[1].clone();
        let clip = transcript::clips(doc, seq)[0].0;
        for part in &mut row.pieces {
            let Piece::Said(word) = part else { panic!() };
            word.spot.clip = clip;
        }
        row
    }

    #[test]
    fn saved_onset_inside_a_whole_token_survives_reflow_without_duplicate_spots() {
        let doc = source_project().document;
        let seq = doc_view::showing(&doc).unwrap();
        let mut source = source_row(&doc, seq);
        for (part, token) in source.pieces.iter_mut().zip(["前", "學"]) {
            let Piece::Said(word) = part else {
                unreachable!()
            };
            word.text = token.into();
        }
        let mut split = source.split(1).unwrap();
        split[1].at = split[1].at + TickDur::from_millis(100).unwrap();
        split[1] = split[1].corrected("学").unwrap();
        let command = publish(&doc, seq, &split, &BTreeMap::new()).unwrap();
        let saved = reopen(&made(&doc, &command).unwrap().0);
        let mut rows = vec![source];
        restore(&saved, seq, &mut rows);
        assert_eq!(rows, split);
    }

    #[test]
    fn recognition_keeps_script_and_punctuation_through_reopen_and_srt() {
        let doc = source_project().document;
        let seq = doc_view::showing(&doc).unwrap();
        for (language, text) in [
            (Some("zh"), "學習。"),
            (None, "東京で體驗。"),
            (Some("ja"), "後でまた。"),
            (Some("ko"), "後에，"),
        ] {
            let clip = transcript::clips(&doc, seq)[0].0;
            let words = text
                .chars()
                .enumerate()
                .map(|(i, ch)| {
                    let mut token =
                        super::super::tests::word(i, 1.0 + 0.4 * i as f64, &ch.to_string());
                    token.spot.clip = clip;
                    token
                })
                .collect();
            let rows = sentences::lay(&[Line { words }], &[], &[], language);
            let command = publish(&doc, seq, &rows, &BTreeMap::new()).unwrap();
            let saved = reopen(&made(&doc, &command).unwrap().0);
            let title = saved
                .items
                .iter()
                .find_map(|(_, item)| doc_view::title(item))
                .unwrap();
            assert_eq!(title.content, text);
            assert!(
                title
                    .words
                    .iter()
                    .map(|w| w.from)
                    .eq(0..text.chars().count() as u32)
            );
            let exported = crate::srt::write(&crate::srt::title_cues(&saved, None));
            assert!(exported.contains(text), "{exported}");
        }
    }

    #[test]
    fn review_identity_requires_a_single_source_bound_lane_and_survives_restyling() {
        let opened = source_project();
        let doc = opened.document.tables();
        let seq = doc_view::showing(doc).unwrap();
        let row = source_row(doc, seq);
        let mut reviewed = row.corrected("改好的字幕").unwrap();
        reviewed.marks.insert(0);
        let rows = std::slice::from_ref(&reviewed);
        let command = publish(doc, seq, rows, &BTreeMap::new()).unwrap();
        let (native, _) = made(&opened.document, &command).unwrap();
        let model = native.tables();
        let lane = model
            .items
            .iter()
            .find(|(_, item)| model.is_caption(item))
            .unwrap()
            .1
            .lane;
        let look = model.lanes.get(lane).unwrap().captions.clone().unwrap();
        let mut foreign = cue(&reviewed, doc_view::tick(3.0), None).unwrap();
        foreign.heard = None;
        let external = Command::PlaceCaptions {
            cues: vec![foreign],
            look: look.clone(),
            lane: None,
        };
        let (ordinary, _) = made(&opened.document, &external).unwrap();
        assert!(!review_lane(ordinary.tables(), lane));
        assert!(!sentences::hints(ordinary.tables(), seq).is_empty());

        let mut changed = look;
        changed.title.word_looks.as_mut().unwrap().keyword.color = Some(Color::rgb(0, 0, 255));
        let (restyled, _) = made(
            &native,
            &Command::SetCaptionLook {
                lane,
                look: Some(changed),
            },
        )
        .unwrap();
        let mut restored = vec![row.clone()];
        restore(reopen(&restyled).tables(), seq, &mut restored);
        assert_eq!(restored, rows);
        let (dual, _) = made(&restyled, &external).unwrap();
        assert!(!review_lane(dual.tables(), lane));
        let mut untouched = vec![row.clone()];
        restore(dual.tables(), seq, &mut untouched);
        assert_eq!(untouched, [row]);
    }

    #[test]
    fn proofreading_keeps_the_selected_caption_and_splits_and_joins_its_look() {
        use concat_doc::model::{Motion, Move, TextRun};
        let opened = source_project();
        let doc = opened.document.tables();
        let seq = doc_view::showing(doc).unwrap();
        let mut row = source_row(doc, seq);
        for (part, token) in row.pieces.iter_mut().zip(["字幕", "测试"]) {
            let Piece::Said(w) = part else { panic!() };
            w.text = token.into();
        }
        let rows = std::slice::from_ref(&row);
        let command = publish(doc, seq, rows, &BTreeMap::new()).unwrap();
        let (native, _) = made(&opened.document, &command).unwrap();
        let (item, clip) = native
            .tables()
            .items
            .iter()
            .find(|(_, clip)| doc_view::title(clip).is_some())
            .unwrap();
        let mut title = doc_view::title(clip).unwrap().clone();
        assert!((title.font_size * 1920.0 - 80.0).abs() < 1e-6);
        assert_eq!(clip.picture.offset_y.value, 0.25);
        title.runs.push(TextRun {
            start: 1,
            end: 3,
            italic: Some(true),
            ..Default::default()
        });
        let fade = Move {
            name: "fade".into(),
            len: clip.len,
        };
        let motion = Motion {
            enter: Some(fade.clone()),
            exit: Some(fade),
            ..Default::default()
        };
        let style = Command::UpdateClip {
            item,
            patch: ItemPatch {
                title: Some(title),
                motion: Some(motion.clone()),
                ..Default::default()
            },
        };
        let (styled, _) = made(&native, &style).unwrap();
        let apply = |doc: &Document<Model>, before: &[Row], after: &[Row]| {
            let cmd = sync(doc.tables(), seq, before, after, &BTreeMap::new()).unwrap();
            made(doc, &cmd).unwrap().0
        };
        let mut marked = [row.corrected("字幕测验").unwrap()];
        marked[0].marks.insert(2);
        let changed = apply(&styled, rows, &marked);
        let changed_clip = changed.tables().items.get(item).unwrap();
        assert_eq!(changed_clip.picture.motion, motion);
        assert!(doc_view::title(changed_clip).unwrap().words[2].keyword);
        let halves = marked[0].split(1).unwrap();
        let divided = apply(&changed, &marked, &halves);
        let saved = concat_doc::file::write(&divided);
        let reopened = concat_doc::file::read(saved.as_bytes()).unwrap();
        let split = reopened.document.tables();
        let (right, _, _) = split.items.index().on_lane(clip.lane).last().unwrap();
        let head = split.items.get(item).unwrap();
        let tail = split.items.get(right).unwrap();
        assert_eq!(head.picture.motion.enter, motion.enter);
        assert_eq!(tail.picture.motion.exit, motion.exit);
        assert_eq!(doc_view::title(head).unwrap().runs[0].end, 2);
        assert_eq!(doc_view::title(tail).unwrap().runs[0].start, 0);
        assert!(doc_view::title(tail).unwrap().words[0].keyword);
        let joined = apply(&reopened.document, &halves, &marked);
        let joined_clip = joined.tables().items.get(item).unwrap();
        assert_eq!(joined_clip.picture.motion, motion);
        let joined_title = doc_view::title(joined_clip).unwrap();
        assert_eq!(joined_title.content, "字幕测验");
        assert_eq!(joined_title.runs[1].start, 2);
        assert_eq!(joined_title.runs[1].end, 3);
        assert!(joined_title.words[2].keyword);
        let conflict = Command::UpdateClip {
            item: right,
            patch: ItemPatch {
                opacity: Some(0.5),
                ..Default::default()
            },
        };
        let (conflicting, _) = made(&reopened.document, &conflict).unwrap();
        assert!(
            sync(
                conflicting.tables(),
                seq,
                &halves,
                &marked,
                &BTreeMap::new()
            )
            .is_none()
        );
    }

    #[test]
    fn rewritten_phrase_times_cover_the_whole_spoken_range() {
        let row = super::super::tests::rows()[1]
            .corrected("新的文稿")
            .unwrap();
        let title = cue(&row, doc_view::tick(2.0), None).unwrap();
        assert_eq!(title.times.len(), 4);
        assert!((title.times[2].start - 0.45).abs() < 1e-6);
        assert!((title.times[3].end - 0.9).abs() < 1e-6);
    }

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
