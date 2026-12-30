// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Jareer Abdullah and Concat contributors

//! Commit corrections with the native timeline history. Only a split dialog
//! holds pending changes until the user accepts or cancels its preview.
use super::*;

/// One batch, in the current timeline only. The original rows restore the
/// selection on undo. The removed rows are read-only and timed after ripple.
pub(super) struct CutReview {
    pub(super) original: Vec<Row>,
    pub(super) checked: BTreeSet<usize>,
    removed: Vec<(Tick, String)>,
}

#[derive(Default)]
pub(super) struct Review {
    // One snapshot before the first edit. Discard if the source rows change.
    original: Option<Vec<Row>>,
    undo: Vec<(usize, usize, Vec<Row>)>,
    pub(super) checking: bool,
    segmentation: Option<usize>,
}

impl Review {
    pub(super) fn keep(&mut self, rows: &[Row]) -> bool {
        if self.original.as_deref() == Some(rows) {
            return true;
        }
        self.original = None;
        self.undo.clear();
        self.segmentation = None;
        false
    }

    fn change(&mut self, rows: &mut Vec<Row>, index: usize, count: usize, new: Vec<Row>) {
        self.original.get_or_insert_with(|| rows.clone());
        let size = new.len();
        let old = rows.splice(index..index + count, new).collect();
        self.undo.push((index, size, old));
    }

    fn undo(&mut self, rows: &mut Vec<Row>) -> bool {
        let Some((index, count, old)) = self.undo.pop() else {
            return false;
        };
        rows.splice(index..index + count, old);
        if self.undo.is_empty() {
            self.original = None;
        }
        true
    }

    fn reset_splits(&mut self, rows: &mut Vec<Row>) {
        if let Some(start) = self.segmentation {
            while self.undo.len() > start {
                self.undo(rows);
            }
        }
    }
}

impl Row {
    pub(crate) fn text(&self) -> String {
        let mut text = String::new();
        for piece in &self.pieces {
            if let Piece::Said(w) = piece
                && !w.text.trim().is_empty()
            {
                append_transcript_token(&mut text, w.text.trim());
            }
        }
        text
    }

    /// Keep Latin abbreviations together, while letting each Han character
    /// be styled independently. Bounds count Unicode scalars like TextRun.
    pub(crate) fn glyphs(&self) -> Vec<(usize, String)> {
        let mut chunks: Vec<(usize, String)> = Vec::new();
        for (i, c) in self.text().chars().enumerate() {
            if c.is_ascii_alphanumeric()
                && let Some((_, chunk)) = chunks.last_mut()
                && chunk.len() < 5
                && chunk.chars().all(|ch| ch.is_ascii_alphanumeric())
            {
                chunk.push(c);
            } else {
                chunks.push((i, c.to_string()))
            }
        }
        chunks
    }

    fn speech(&self) -> Option<&Placed> {
        match self.pieces.first()? {
            Piece::Said(w) => Some(w),
            _ => None,
        }
    }

    /// Corrections keep all word spots for cuts. Spreading a replacement
    /// across the old words would invent subword timings, so treat it as
    /// one unit for manual splitting.
    pub(super) fn corrected(&self, text: &str) -> Option<Self> {
        let text = text.trim();
        if text.is_empty() || text.chars().count() > 256 || text == self.text() {
            return None;
        }
        self.speech()?;
        let mut row = self.clone();
        // Keep highlights outside the changed range, including shifted suffixes.
        let previous: Vec<_> = self.text().chars().collect();
        let next: Vec<_> = text.chars().collect();
        let prefix = previous
            .iter()
            .zip(&next)
            .take_while(|(a, b)| a == b)
            .count();
        let suffix = previous[prefix..]
            .iter()
            .rev()
            .zip(next[prefix..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        row.marks = self
            .marks
            .iter()
            .filter_map(|&i| {
                if i < prefix {
                    Some(i)
                } else if i >= previous.len() - suffix {
                    Some(i + next.len() - previous.len())
                } else {
                    None
                }
            })
            .collect();
        // A script often adds punctuation to every line. Keep timed tokens
        // (and any restart flags) when only the sentence ending changed.
        let ending = |c: char| {
            matches!(
                c,
                '，' | '。'
                    | '！'
                    | '？'
                    | '、'
                    | '：'
                    | '；'
                    | '…'
                    | ','
                    | '.'
                    | '!'
                    | '?'
                    | ':'
                    | ';'
            )
        };
        let old = self.text();
        let stem = old.trim_end_matches(ending);
        if !stem.is_empty()
            && stem == text.trim_end_matches(ending)
            && let Some(Piece::Said(last)) = row
                .pieces
                .iter_mut()
                .rev()
                .find(|p| matches!(p, Piece::Said(w) if !w.text.trim().is_empty()))
            && let Some(word) = last.text.trim().strip_suffix(&old[stem.len()..])
            && !word.is_empty()
        {
            last.text = format!("{word}{}", &text[stem.len()..]);
            return Some(row);
        }
        // A correction supersedes the recognizer's deletion suggestion.
        for piece in &mut row.pieces {
            if let Piece::Said(w) = piece {
                w.filler = None;
            }
        }
        // Retain word boundaries on same-length corrections.
        let letters = next;
        if old.chars().count() == letters.len()
            && old
                .chars()
                .zip(&letters)
                .all(|(a, b)| a.is_whitespace() == b.is_whitespace() && is_cjk(a) == is_cjk(*b))
        {
            let mut offset = 0;
            for piece in &mut row.pieces {
                let Piece::Said(w) = piece else { return None };
                let token = w.text.trim();
                let start = old[offset..].find(token)? + offset;
                let first = old[..start].chars().count();
                offset = start + token.len();
                w.text = letters[first..first + token.chars().count()]
                    .iter()
                    .collect();
            }
            if row.text() == text {
                return Some(row);
            }
        }
        for (i, piece) in row.pieces.iter_mut().enumerate() {
            let Piece::Said(w) = piece else { return None };
            w.text = if i == 0 { text.into() } else { String::new() };
        }
        Some(row)
    }

    pub(super) fn split(&self, word: usize) -> Option<Vec<Self>> {
        if word == 0 || word >= self.pieces.len() {
            return None;
        }
        let mut left = self.clone();
        let right = left.pieces.split_off(word);
        let mut right = Row {
            marks: BTreeSet::new(),
            at: right.first()?.from(),
            pieces: right,
        };
        if right.at <= left.at || left.text().is_empty() || right.text().is_empty() {
            return None;
        }
        let offset = self.text().chars().count() - right.text().chars().count();
        let keep = left.text().chars().count();
        left.marks.retain(|n| *n < keep);
        right.marks = self
            .marks
            .iter()
            .filter_map(|n| n.checked_sub(offset))
            .collect();
        Some(vec![left, right])
    }

    /// The native Slint caret counts UTF-8 bytes, whereas highlights count
    /// characters. Prefer the recognizer's boundary. Only interpolate when
    /// the caret falls inside a timed token (or a corrected phrase).
    fn split_at_caret(&self, byte: usize) -> Option<Vec<Self>> {
        let text = self.text();
        let (head, tail) = text.split_at_checked(byte)?;
        if head.trim().is_empty() || tail.trim().is_empty() {
            return None;
        }
        let mut cursor = 0;
        for (i, piece) in self.pieces.iter().enumerate() {
            let Piece::Said(word) = piece else {
                return None;
            };
            let token = word.text.trim();
            if token.is_empty() {
                continue;
            }
            let start = cursor + text[cursor..].find(token)?;
            cursor = start + token.len();
            if byte <= start {
                return self.split(i);
            }
            if byte >= cursor {
                continue;
            }
            let (prefix, suffix) = token.split_at_checked(byte - start)?;
            if prefix.trim().is_empty() || suffix.trim().is_empty() {
                return None;
            }
            let from = self.at.max(word.from);
            let duration = word.to.checked_since(from)?.get();
            let offset =
                duration.checked_mul(prefix.chars().count() as i64)? / token.chars().count() as i64;
            let at = from + TickDur::new(offset);
            if at <= from || at >= word.to {
                return None;
            }
            let mut left = self.clone();
            let mut right = left.pieces.split_off(i);
            let mut first = word.clone();
            first.text = prefix.trim_end().into();
            first.to = at;
            let Piece::Said(next) = &mut right[0] else {
                return None;
            };
            next.text = suffix.trim_start().into();
            next.from = at;
            left.pieces.push(Piece::Said(first));
            let keep = head.trim_end().chars().count();
            let shift = text.chars().count() - tail.trim_start().chars().count();
            left.marks.retain(|n| *n < keep);
            let marks = self
                .marks
                .iter()
                .filter_map(|n| n.checked_sub(shift))
                .collect();
            return Some(vec![
                left,
                Row {
                    at,
                    pieces: right,
                    marks,
                },
            ]);
        }
        None
    }

    pub(crate) fn join(&self, other: &Row) -> Option<Self> {
        if self.speech()?.spot.clip != other.speech()?.spot.clip
            || other.at <= self.at
            || doc_view::secs(other.at) - doc_view::secs(self.pieces.last()?.to()) > 0.8
            || self.pieces.len() + other.pieces.len() > 64
        {
            return None;
        }
        let mut row = self.clone();
        // Rejoining two halves of one word must not insert a Latin space.
        if let (Some(Piece::Said(a)), Some(Piece::Said(b))) =
            (row.pieces.last_mut(), other.pieces.first())
            && a.spot == b.spot
            && a.to == b.from
        {
            a.text.push_str(&b.text);
            a.to = b.to;
            row.pieces.extend_from_slice(&other.pieces[1..]);
        } else {
            row.pieces.extend_from_slice(&other.pieces);
        }
        let offset = row.text().chars().count() - other.text().chars().count();
        row.marks.extend(other.marks.iter().map(|n| offset + n));
        Some(row)
    }
}

pub(super) fn terms(rows: &[Row], query: &str) -> Vec<(Place, Place)> {
    let mut hits = Vec::new();
    let list: Vec<_> = query
        .split([',', '，', '、', ';', '；'])
        .map(plain)
        .filter(|s| !s.is_empty())
        .take(100)
        .collect();
    if list.is_empty() {
        return hits;
    }
    for (i, row) in rows.iter().enumerate() {
        let text = plain(&row.text());
        if list.iter().any(|term| text.contains(term)) {
            hits.push(((i, 0), (i, row.pieces.len() - 1)));
        }
    }
    hits
}

const LOCAL_TERMS: &str = "国家级,最高级,世界第一,全网第一,全网最低,百分百有效,包治百病,永久治愈,保证收益,稳赚不赔,零风险,绝对安全,史上最强,第一品牌,独家秘方";

/// Shorten long captions using real word boundaries. The length is a target:
/// never break inside an untimed correction or move a word into another cue.
fn shorten(rows: &[Row], target: usize) -> Option<Vec<Row>> {
    if !(4..=24).contains(&target) {
        return None;
    }
    let mut out = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let mut rest = row.clone();
        let stop = rows.get(index + 1).map(|next| next.at);
        loop {
            let n = rest.text().chars().count();
            if n <= target {
                break;
            }
            let ideal = n.div_ceil(n.div_ceil(target));
            let protected =
                concat_speech::words::chinese::protected(rest.pieces.iter().map(|p| match p {
                    Piece::Said(w) => w.text.trim(),
                    Piece::Pause(_) => "",
                }));
            let best = (1..rest.pieces.len())
                .filter_map(|i| Some((i, rest.split(i)?)))
                .filter(|(_, pair)| stop.is_none_or(|end| pair[1].at < end))
                .min_by_key(|(i, pair)| {
                    let left = pair[0].text();
                    let len = left.chars().count();
                    let orphan = len.min(n.saturating_sub(len)) < 2;
                    let right = pair[1].text();
                    let penalty = sentences::phrase_cost(&left, &right).round() as i32;
                    let compound = [
                        "高质量",
                        "高效率",
                        "高清晰",
                        "高精度",
                        "低成本",
                        "性价比",
                        "视频剪辑",
                        "口播剪辑",
                        "一键包装",
                        "智能识别",
                        "文字快剪",
                        "关键词",
                        "短视频",
                        "人工智能",
                        "自动识别",
                        "语音识别",
                        "字幕高亮",
                        "动态字幕",
                        "背景音乐",
                    ]
                    .iter()
                    .any(|term| {
                        term.char_indices().skip(1).any(|(index, _)| {
                            left.ends_with(&term[..index]) && right.starts_with(&term[index..])
                        })
                    });
                    (
                        len > target,
                        compound || protected[*i - 1],
                        orphan,
                        len.abs_diff(ideal) as i32 * 2 + penalty,
                    )
                })
                .map(|(_, pair)| pair);
            let Some(mut pair) = best else { break };
            rest = pair.pop()?;
            out.push(pair.pop()?);
        }
        out.push(rest);
    }
    (out.len() > rows.len()).then_some(out)
}

// ASCII folding preserves byte offsets, including in mixed Chinese/English captions.
fn occurrences(text: &str, query: &str) -> Vec<usize> {
    text.to_ascii_lowercase()
        .match_indices(&query.to_ascii_lowercase())
        .map(|(pos, _)| pos)
        .collect()
}

fn replace(rows: &[Row], query: &str, input: &str, current: Option<usize>) -> Option<Vec<Row>> {
    if query.trim().is_empty() || input.trim().is_empty() || query == input.trim() {
        return None;
    }
    let mut out = rows.to_vec();
    let mut index = 0;
    for row in &mut out {
        let text = row.text();
        let mut result = String::new();
        let mut from = 0;
        for pos in occurrences(&text, query) {
            if current.is_none_or(|n| n == index) {
                result.push_str(&text[from..pos]);
                result.push_str(input.trim());
                from = pos + query.len();
            }
            index += 1;
        }
        if from > 0 {
            result.push_str(&text[from..]);
            if result != text {
                *row = row.corrected(&result)?;
            }
        }
    }
    (out != rows).then_some(out)
}

// Shared by the manuscript category counts and the review selection.
fn suggestion_kind(row: &Row) -> Option<usize> {
    if matches!(row.pieces.as_slice(), [Piece::Pause(_)]) {
        return Some(0);
    }
    match row.suggestion()? {
        Kind::Repeat => Some(1),
        Kind::Hesitation => Some(2),
        Kind::Phrase => None,
    }
}

impl TranscriptPane {
    pub(crate) fn split_pending(&self) -> bool {
        self.review
            .segmentation
            .is_some_and(|start| self.review.undo.len() > start)
    }

    pub(crate) fn suggestions_by_kind(&self) -> [i32; 3] {
        let mut counts = [0; 3];
        for kind in self.rows.iter().filter_map(suggestion_kind) {
            counts[kind] += 1;
        }
        counts
    }

    fn select_suggestions(&mut self, mask: usize) {
        self.selected = None;
        self.checked = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, row)| {
                let kind = suggestion_kind(row)?;
                (mask & (1 << kind) != 0).then_some(i)
            })
            .collect();
    }

    pub(crate) fn over_limit(script: &str, limit: usize) -> usize {
        script
            .split(['｜', '\n'])
            .filter(|part| {
                let part = part.trim();
                let speech = part
                    .strip_prefix('[')
                    .and_then(|p| p.split_once("s]"))
                    .filter(|(n, _)| n.parse::<f64>().is_ok())
                    .map_or(part, |(_, rest)| rest);
                speech.chars().filter(|c| !c.is_whitespace()).count() > limit
            })
            .count()
    }

    pub(crate) fn current_terms(&self) -> String {
        if !self.review.checking {
            return String::new();
        }
        let Some(((i, _), _)) = self.finds.get(self.find) else {
            return String::new();
        };
        let line = plain(&self.rows[*i].text());
        self.query
            .split([',', '，', '、', ';', '；'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .take(100)
            .filter(|s| {
                let pattern = plain(s);
                !pattern.is_empty() && line.contains(&pattern)
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
            .join("、")
    }

    pub(super) fn retained_suggestions(&self, rows: &[Row]) -> BTreeSet<usize> {
        self.checked
            .iter()
            .filter_map(|&old| {
                let row = self.rows.get(old).filter(|r| r.invalid())?;
                let index = rows.partition_point(|r| r.at < row.at);
                (rows.get(index) == Some(row)).then_some(index)
            })
            .collect()
    }

    /// Map each removed row to the real cut edge, after subtracting earlier
    /// cuts once. Adjacent pauses and retakes may share a single joined span.
    pub(super) fn capture_cut(&self, spans: &[(Tick, Tick)]) -> Option<CutReview> {
        if self.selected.is_some() || self.checked.is_empty() {
            return None;
        }
        let mut removed = Vec::new();
        let mut elapsed = TickDur::ZERO;
        let mut spans = spans.iter().copied().peekable();
        for &index in &self.checked {
            let row = self.rows.get(index)?;
            if !row.invalid() {
                return None;
            }
            let start = row.pieces.first()?.from();
            let end = row.pieces.last()?.to();
            while let Some((a, b)) = spans.next_if(|&(_, b)| b <= start) {
                elapsed = elapsed + (b - a);
            }
            let Some(&(edge, _)) = spans.peek() else {
                break;
            };
            if edge >= end {
                continue;
            }
            let text = if let [Piece::Pause((a, b))] = row.pieces.as_slice() {
                format!(
                    "{} {:.1}s",
                    t("transcript.silence"),
                    self.pause_length(*a, *b)
                )
            } else {
                row.text()
            };
            removed.push((edge - elapsed, text));
        }
        (!removed.is_empty()).then(|| CutReview {
            original: self.rows.clone(),
            checked: self.checked.clone(),
            removed,
        })
    }

    pub(crate) fn removed_rows(&self) -> &[(Tick, String)] {
        self.before_cut.as_ref().map_or(&[], |cut| &cut.removed)
    }

    pub(crate) fn manuscript_text(&self) -> String {
        self.rows
            .iter()
            .map(Row::text)
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub(crate) fn exact_matches(&self) -> usize {
        if self.query.trim().is_empty() || self.review.checking {
            return 0;
        }
        self.rows
            .iter()
            .map(|row| occurrences(&row.text(), &self.query).len())
            .sum()
    }
    pub(crate) fn can_undo_review(&self) -> bool {
        !self.review.undo.is_empty()
    }
    pub(crate) fn checked_terms(&self) -> impl Iterator<Item = usize> + '_ {
        self.finds.iter().map(|(p, _)| p.0)
    }
    pub(super) fn matches(&self) -> Vec<(Place, Place)> {
        if self.review.checking {
            terms(&self.rows, &self.query)
        } else {
            if !self.query.trim().is_empty() {
                let mut hits = Vec::new();
                for (i, row) in self.rows.iter().enumerate() {
                    let matches = occurrences(&row.text(), &self.query);
                    if matches.is_empty() {
                        continue;
                    }
                    let mut text = String::new();
                    let mut ends = Vec::new();
                    for piece in &row.pieces {
                        if let Piece::Said(w) = piece
                            && !w.text.trim().is_empty()
                        {
                            append_transcript_token(&mut text, w.text.trim());
                        }
                        ends.push(text.len());
                    }
                    for pos in matches {
                        let from = ends.partition_point(|&end| end <= pos);
                        let to = ends.partition_point(|&end| end < pos + self.query.len());
                        hits.push(((i, from), (i, to)));
                    }
                }
                if !hits.is_empty() {
                    return hits;
                }
            }
            found(&self.rows, &self.query)
        }
    }
    pub(super) fn review_action(
        &mut self,
        action: usize,
        line: usize,
        word: usize,
        input: String,
        studio: &mut Studio,
    ) {
        let suggestions: BTreeSet<_> = self
            .checked
            .iter()
            .filter_map(|&i| self.rows.get(i))
            .filter(|row| row.invalid())
            .flat_map(|row| &row.pieces)
            .map(Piece::from)
            .collect();
        match action {
            22 => {
                if let Some((edge, _)) = self.removed_rows().get(line) {
                    studio.seek(doc_view::secs(*edge) as f32);
                }
                return;
            }
            20 => {
                self.select_suggestions(word);
                if !self.checked.is_empty() {
                    self.take(TranscriptMsg::CutSelected, studio);
                }
                return;
            }
            15 => {
                self.review.segmentation = Some(self.review.undo.len());
                return;
            }
            16 | 17 => {
                let before = self.review.undo.len();
                self.review.reset_splits(&mut self.rows);
                if action == 17 {
                    self.review.segmentation = None;
                }
                if self.review.undo.len() == before {
                    return;
                }
            }
            18 => {
                self.review.segmentation = None;
                if self.review.undo.is_empty() {
                    return;
                }
            }
            19 => {
                studio.notify(&t("transcript.noVoiceHere"), false);
                return;
            }
            0 => {
                if self.can_undo_review() {
                    studio.notify(&t("transcript.undoBeforeMatch"), false);
                    return;
                }
                self.match_script = !self.match_script;
                self.lay(studio);
                let status = if !self.match_script {
                    t("transcript.rawSpeech")
                } else if self.hints.is_empty() {
                    t("transcript.noScript")
                } else {
                    t("transcript.alignedSpeech")
                };
                studio.notify(&status, false);
                return;
            }
            2 => {
                self.review.checking = true;
                self.query = if input.trim().is_empty() {
                    LOCAL_TERMS.to_owned()
                } else {
                    format!("{LOCAL_TERMS},{input}")
                };
                self.finds = self.matches();
                self.find = 0;
                self.go_to_find(studio);
                return;
            }
            6 => {
                if !self.review.undo(&mut self.rows) {
                    return;
                }
            }
            // A single edit in the review undo stack, even for a whole script.
            3 | 7 | 8 | 14 | 21 => {
                let next = match action {
                    21 => {
                        let mut next = self.rows.clone();
                        for row in &mut next {
                            row.marks.clear();
                        }
                        (next != self.rows).then_some(next)
                    }
                    14 => shorten(&self.rows, word),
                    8 => manuscript::align(&self.rows, &input).filter(|v| v != &self.rows),
                    _ => replace(
                        &self.rows,
                        &self.query,
                        &input,
                        (action == 3).then_some(self.find),
                    ),
                };
                let Some(next) = next else {
                    let message = match action {
                        8 => t("transcript.scriptMismatch"),
                        14 => t("transcript.noBreak"),
                        _ => t("transcript.noReviewChange"),
                    };
                    studio.notify(&message, false);
                    return;
                };
                let count = self.rows.len();
                self.review.change(&mut self.rows, 0, count, next);
            }
            13 => {
                use crate::panes::speech::SpeechMsg;
                if studio.speech.running || (studio.speech.open && !studio.speech.text.is_empty()) {
                    studio.notify(&t("transcript.voiceBusy"), false);
                    return;
                }
                if let Some(row) = self.rows.get(line).filter(|row| row.speech().is_some())
                    && !input.trim().is_empty()
                {
                    studio.seek(doc_view::secs(row.at) as f32);
                    studio.handle(Msg::Speech(SpeechMsg::Open));
                    // Do not bind this recording to a previously selected title.
                    studio.speech.clip = None;
                    studio.handle(Msg::Speech(SpeechMsg::TextEdited(input)));
                }
                return;
            }
            _ => {
                let Some(row) = self.rows.get(line) else {
                    return;
                };
                let change = match action {
                    1 => row.corrected(&input).map(|r| (1, vec![r])),
                    10 => {
                        let glyphs = row.glyphs();
                        let Some((start, token)) = glyphs.get(word) else {
                            return;
                        };
                        if token.trim().is_empty() {
                            return;
                        }
                        let mut changed = row.clone();
                        let range = *start..*start + token.chars().count();
                        let mark = !changed.marks.contains(start);
                        for i in range {
                            if mark {
                                changed.marks.insert(i);
                            } else {
                                changed.marks.remove(&i);
                            }
                        }
                        Some((1, vec![changed]))
                    }
                    23 => {
                        if row.text() != input || word == 0 || word >= input.len() {
                            return;
                        }
                        row.split_at_caret(word).map(|v| (1, v))
                    }
                    4 => row.split(word).map(|v| (1, v)),
                    5 => self
                        .rows
                        .get(line + 1)
                        .and_then(|next| row.join(next))
                        .map(|r| (2, vec![r])),
                    _ => None,
                };
                let Some((count, new)) = change else {
                    studio.notify(&t("transcript.noReviewChange"), false);
                    return;
                };
                self.review.change(&mut self.rows, line, count, new);
            }
        }
        if self.review.segmentation.is_none()
            && let Some(before) = self.review.original.take()
        {
            self.review.undo.clear();
            let command = self
                .of
                .and_then(|seq| manuscript::sync(studio.committed(), seq, &before, &self.rows));
            if let Some(command) = command {
                if studio.apply(command).is_some() {
                    self.match_script = true;
                    self.lay(studio);
                    if matches!(action, 1 | 5 | 10 | 23)
                        && let Some(row) = self.rows.get(line)
                    {
                        self.show_caption(studio, row, row.at);
                    }
                } else {
                    self.rows = before;
                }
            } else {
                self.rows = before;
                studio.notify(&t("transcript.protectedCaptions"), true);
            }
        }
        self.laid += 1;
        self.selected = None;
        self.checked = self
            .invalid_indices()
            .into_iter()
            .filter(|i| {
                self.rows[*i]
                    .pieces
                    .iter()
                    .all(|p| suggestions.contains(&p.from()))
            })
            .collect();
        self.saving = seconds(self.strike(studio.committed()).saved());
        self.finds = self.matches();
        if action == 3 && !self.finds.is_empty() {
            let inserted = occurrences(input.trim(), &self.query).len();
            self.find = (self.find + inserted) % self.finds.len();
        } else {
            self.find = self.find.min(self.finds.len().saturating_sub(1));
        }
        if action == 3 || action == 7 {
            self.go_to_find(studio)
        }
    }
}

fn append_transcript_token(text: &mut String, token: &str) {
    if text.is_empty() {
        text.push_str(token);
        return;
    }
    let previous = text.chars().last().unwrap_or_default();
    let first = token.chars().next().unwrap_or_default();
    let punctuation = first.is_ascii_punctuation()
        || matches!(
            first,
            '，' | '。' | '！' | '？' | '、' | '：' | '；' | '）' | '」'
        );
    let previous_cjk = is_cjk(previous);
    let first_cjk = is_cjk(first);
    let needs_space = !punctuation && !previous_cjk && !first_cjk;
    if needs_space {
        text.push(' ');
    }
    text.push_str(token);
}

fn is_cjk(ch: char) -> bool {
    matches!(ch,
        '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}')
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replacement_is_per_occurrence_or_one_atomic_batch() {
        let mut rows = super::super::tests::rows();
        rows[1] = rows[1].corrected("今天今天").unwrap();
        rows[3] = rows[3].corrected("今天开拍").unwrap();
        let first = replace(&rows, "今天", "明天", Some(1)).unwrap();
        assert_eq!(first[1].text(), "今天明天");
        assert_eq!(first[3].text(), "今天开拍");
        let all = replace(&rows, "今天", "明天", None).unwrap();
        assert_eq!(all[1].text(), "明天明天");
        assert_eq!(all[3].text(), "明天开拍");
        assert_eq!(all[2], rows[2]);
        assert!(replace(&rows, "今天", &"测".repeat(257), None).is_none());
    }

    #[test]
    fn script_keeps_pauses_and_rejects_unrelated_content() {
        let rows = super::super::tests::rows();
        let aligned = manuscript::align(&rows, "So, we! We can go.").unwrap();
        assert_eq!(aligned[1].text(), "So, we!");
        assert_eq!(aligned[3].text(), "We can go.");
        assert_eq!(aligned[2], rows[2]);
        assert!(manuscript::align(&rows, "另一段内容").is_none());
        assert!(manuscript::align(&rows, &"a".repeat(5001)).is_none());
    }

    #[test]
    fn category_review_selects_only_requested_intervals_and_never_edits_rows() {
        let mut pane = TranscriptPane {
            rows: super::super::tests::rows(),
            ..Default::default()
        };
        for (i, kind) in [(1, Kind::Repeat), (3, Kind::Hesitation)] {
            for piece in &mut pane.rows[i].pieces {
                if let Piece::Said(word) = piece {
                    word.filler = Some(kind);
                }
            }
        }
        let original = pane.rows.clone();
        assert_eq!(pane.suggestions_by_kind(), [2, 1, 1]);
        pane.select_suggestions(1);
        assert_eq!(pane.checked, BTreeSet::from([0, 2]));
        pane.select_suggestions(2);
        assert_eq!(pane.checked, BTreeSet::from([1]));
        pane.select_suggestions(4);
        assert_eq!(pane.checked, BTreeSet::from([3]));
        pane.select_suggestions(7);
        assert_eq!(pane.checked, pane.invalid_indices());
        assert_eq!(pane.rows, original);
    }

    #[test]
    fn manuscript_length_and_bilingual_search_preserve_time_markers() {
        assert_eq!(
            TranscriptPane::over_limit("[0.8s] Hello ｜ 大家好\n[1.1s] 开拍", 3),
            1
        );
        let row = super::super::tests::rows()[1]
            .corrected("开拍Ai口播AI")
            .unwrap();
        assert_eq!(occurrences(&row.text(), "ai"), [6, 14]);
        let result = replace(&[row], "ai", "AI", None).unwrap();
        assert_eq!(result[0].text(), "开拍AI口播AI");
    }

    #[test]
    fn punctuation_after_matching_keeps_word_slots_splittable() {
        let rows = super::super::tests::rows();
        let line = rows[1].corrected("今天").unwrap();
        // Use the original two timed words; changing their lengths would
        // intentionally coalesce them.
        let punctuated = rows[1].corrected("So, we，").unwrap();
        let halves = punctuated.split(1).unwrap();
        assert_eq!(halves[1].text(), "we，");
        assert_eq!(halves[1].at, rows[1].pieces[1].from());
        assert_eq!(
            punctuated.corrected("So, we").unwrap().text(),
            rows[1].text()
        );
        assert!(line.split(1).is_none());
    }

    #[test]
    fn review_boundaries_preserve_marks() {
        let mut rows = super::super::tests::rows();
        rows[1].marks.extend([0, 4]);
        let halves = rows[1].split(1).unwrap();
        assert_eq!(halves[1].marks, BTreeSet::from([0]));
        assert_eq!(halves[0].join(&halves[1]), Some(rows[1].clone()));
        assert_eq!(
            terms(&[rows[1].corrected("稳赚不赔").unwrap()], LOCAL_TERMS).len(),
            1
        );
        assert_eq!(
            rows[1].corrected("So, here we").unwrap().marks,
            BTreeSet::from([0, 9])
        );
    }

    #[test]
    fn corrections_keep_cut_identity_and_undo() {
        let mut rows = super::super::tests::rows();
        let original = rows.clone();
        let mut edits = Review::default();
        assert!(rows[0].corrected("voice").is_none());
        let new = rows[1].corrected("新的文稿").unwrap();
        assert_eq!(new.pieces.len(), rows[1].pieces.len());
        assert_eq!(new.text(), "新的文稿");
        assert!(new.split(1).is_none());
        edits.change(&mut rows, 1, 1, vec![new]);
        assert_eq!(terms(&rows, "其他，文稿,文稿"), vec![((1, 0), (1, 1))]);
        assert!(edits.keep(&original));
        assert!(edits.undo(&mut rows));
        assert_eq!(rows, original);
    }

    #[test]
    fn continuous_script_keeps_pauses_out_of_the_caption_text() {
        let pane = TranscriptPane {
            rows: super::super::tests::rows(),
            ..Default::default()
        };
        let text = pane.manuscript_text();
        assert_eq!(text.lines().count(), 2);
        assert!(!text.contains('['));
        let pasted = manuscript::align(&pane.rows, "So, we We can't go!").unwrap();
        assert_eq!(pasted[0], pane.rows[0]);
        assert_eq!(pasted[2], pane.rows[2]);
        assert_eq!(pasted[3].text(), "We can't go!");
        assert!(manuscript::align(&pane.rows, "unrelated").is_none());
    }

    #[test]
    fn resetting_splits_does_not_undo_earlier_corrections() {
        let mut rows = super::super::tests::rows();
        let mut review = Review::default();
        let changed = rows[1].corrected("Edited").unwrap();
        review.change(&mut rows, 1, 1, vec![changed]);
        review.segmentation = Some(review.undo.len());
        let prior = rows.clone();
        let halves = rows[3].split(1).unwrap();
        review.change(&mut rows, 3, 1, halves);
        review.reset_splits(&mut rows);
        assert_eq!(rows, prior);
        assert!(review.undo(&mut rows));
        assert_eq!(rows, super::super::tests::rows());
    }

    #[test]
    fn caret_uses_utf8_and_keeps_word_times_and_highlights() {
        let mut row = super::super::tests::rows()[1].clone();
        let Piece::Said(first) = &mut row.pieces[0] else {
            panic!()
        };
        first.text = "字幕".into();
        let Piece::Said(last) = &mut row.pieces[1] else {
            panic!()
        };
        last.text = "测试".into();
        row.marks = BTreeSet::from([0, 2]);
        for byte in [0, 1, 12, 15] {
            assert!(row.split_at_caret(byte).is_none());
        }
        let split = row.split_at_caret(6).unwrap();
        assert_eq!(split[1].at, row.pieces[1].from());
        let split = row.split_at_caret(3).unwrap();
        assert_eq!(split[1].text(), "幕测试");
        assert_eq!(split[1].marks, BTreeSet::from([1]));
        assert_eq!(split[1].at, doc_view::tick(1.2));
        assert_eq!(split[0].join(&split[1]), Some(row));
    }

    #[test]
    fn split_word_survives_native_save_and_only_selected_half_is_cut() {
        let project = br#"{"concat-project":1,"mint":{"0":10},
          "view":{"showing":"tl1","tabs":["tl1"]},
          "media":{"m8":{"path":"source.mp4","name":"source.mp4","length":46530086400,
          "rate":{"num":30,"den":1},"size":{"width":1080,"height":1920},"has_sound":true}},
          "sequences":{"tl1":{"name":"test","frame":{"width":1080,"height":1920,"rate":{"num":30,"den":1}}}},
          "lanes":{"t2":{"sequence":"tl1","order":"i"}},
          "items":{"c9":{"lane":"t2","start":0,"len":46530086400,"content":{"media":{"media":"m8"}},"name":"source.mp4"}}}"#;
        let opened = concat_doc::file::read(project).unwrap();
        let doc = opened.document.tables();
        let seq = doc_view::showing(doc).unwrap();
        let mut row = super::super::tests::rows()[1].clone();
        for (part, token) in row.pieces.iter_mut().zip(["字幕", "测试"]) {
            let Piece::Said(w) = part else { panic!() };
            w.spot.clip = transcript::clips(doc, seq)[0].0;
            w.text = token.into();
        }
        row.marks.insert(2);
        let split = row.split_at_caret(3).unwrap();
        let command = manuscript::publish(doc, seq, &split).unwrap();
        let (updated, _) = made(&opened.document, &command).unwrap();
        let saved = concat_doc::file::write(&updated);
        let reopened = concat_doc::file::read(saved.as_bytes()).unwrap();
        let active = reopened.document.tables();
        let mut rows = vec![row];
        manuscript::restore(active, seq, &mut rows);
        assert_eq!(rows, split);
        let pane = TranscriptPane {
            rows,
            checked: BTreeSet::from([0]),
            ..Default::default()
        };
        let plan = pane.strike(active);
        assert_eq!(plan.spans, [(split[0].at, split[1].at)]);
        let (cut, _) = made(&reopened.document, &plan.command().unwrap()).unwrap();
        assert_eq!(
            doc_view::duration(active) - doc_view::duration(cut.tables()),
            split[1].at - split[0].at
        );
    }

    #[test]
    fn undoing_a_split_preserves_only_previously_checked_unchanged_pauses() {
        let original = super::super::tests::rows();
        let mut split = original.clone();
        split.splice(1..2, original[1].split(1).unwrap());
        let pane = TranscriptPane {
            rows: split,
            checked: BTreeSet::from([3]),
            ..Default::default()
        };
        assert_eq!(pane.retained_suggestions(&original), BTreeSet::from([2]));
        assert!(pane.retained_suggestions(&original[..2]).is_empty());
    }

    #[test]
    fn deleted_pauses_follow_the_closed_timeline() {
        let pane = TranscriptPane {
            rows: super::super::tests::rows(),
            checked: BTreeSet::from([0, 2]),
            ..Default::default()
        };
        let t = |s| Tick::from_display_seconds(s).unwrap();
        let cut = pane
            .capture_cut(&[(t(0.), t(0.9)), (t(2.), t(4.9))])
            .unwrap();
        assert_eq!(cut.removed[0].0, t(0.));
        assert_eq!(cut.removed[1].0, t(1.1));
    }

    #[test]
    fn split_keeps_compounds_whole_without_changing_the_transcript() {
        let mut row = super::super::tests::rows()[1].clone();
        let Piece::Said(word) = row.pieces[0].clone() else {
            panic!()
        };
        let original = "剪辑一条高质量的口播视频";
        row.pieces = original
            .chars()
            .enumerate()
            .map(|(i, ch)| {
                let mut w = word.clone();
                w.from = doc_view::tick(1.0 + i as f64 * 0.2);
                w.to = doc_view::tick(1.2 + i as f64 * 0.2);
                w.text = ch.to_string();
                Piece::Said(w)
            })
            .collect();
        let lines = shorten(&[row], 8).unwrap();
        assert!(lines.iter().any(|r| r.text().contains("高质量")));
        assert_eq!(lines.iter().map(Row::text).collect::<String>(), original);
    }

    #[test]
    fn automatic_splits_preserve_pauses_words_and_highlights() {
        let mut rows = super::super::tests::rows();
        rows[3].marks.insert(9);
        let out = shorten(&rows, 8).unwrap();
        assert_eq!(out.len(), 5);
        assert_eq!(out[..3], rows[..3]);
        assert_eq!(out[3].join(&out[4]), Some(rows[3].clone()));
        assert!(shorten(&out, 8).is_none());
        assert!(shorten(&rows, 0).is_none());
    }

    #[test]
    fn splits_rejoin_without_swallowing_pauses() {
        let rows = super::super::tests::rows();
        let halves = rows[1].split(1).unwrap();
        assert_eq!(halves[0].join(&halves[1]), Some(rows[1].clone()));
        assert!(rows[1].join(&rows[2]).is_none());
        assert!(rows[1].join(&rows[3]).is_none());
        assert!(rows[1].split(42).is_none());
    }
}
