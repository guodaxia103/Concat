// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Jareer Abdullah and Concat contributors

//! Commit corrections with the native timeline history. Only a split dialog
//! holds pending changes until the user accepts or cancels its preview.
use super::*;

/// Index only deleted labels by native undo step. Do not keep entire
/// documents or a transcript copy per edit.
#[derive(Default)]
pub(super) struct RemovedRows {
    step: Option<concat_doc::Revision>,
    batches: BTreeMap<(concat_doc::Revision, SequenceId), Vec<(Tick, String)>>,
}

impl RemovedRows {
    pub(super) fn show(
        &mut self,
        step: Option<concat_doc::Revision>,
        sequence: SequenceId,
    ) -> bool {
        let active = step.filter(|&id| self.batches.contains_key(&(id, sequence)));
        std::mem::replace(&mut self.step, active) != active
    }

    pub(super) fn record(
        &mut self,
        revisions: impl Iterator<Item = concat_doc::Revision>,
        sequence: SequenceId,
        cut: &mut CutReview,
    ) {
        // Recording a new edit drops redo and can evict older undo steps.
        let mut revisions = revisions.peekable();
        if let Some(&step) = revisions.peek() {
            let kept: BTreeSet<_> = revisions.collect();
            self.batches
                .retain(|(revision, _), _| kept.contains(revision));
            self.batches
                .insert((step, sequence), std::mem::take(&mut cut.removed));
        }
    }
}

/// One batch, in the current timeline only. The original rows restore the
/// selection on undo. The removed rows are read-only and timed after ripple.
pub(super) struct CutReview {
    pub(super) original: Vec<Row>,
    pub(super) checked: BTreeSet<usize>,
    removed: Vec<(Tick, String)>,
}

impl CutReview {
    /// A row's index and clip ID can both change on a ripple. Preserve a
    /// pending checkbox only for the same remaining words or acoustic pause.
    pub(super) fn remaining_checks(&self, rows: &[Row], spans: &[(Tick, Tick)]) -> BTreeSet<usize> {
        self.checked
            .iter()
            .filter_map(|&index| {
                let old = self.original.get(index)?;
                let from = old.pieces.first()?.from();
                let to = old.pieces.last()?.to();
                let mut shift = TickDur::ZERO;
                for &(start, end) in spans {
                    if start >= to {
                        break;
                    }
                    if end > from {
                        return None;
                    }
                    shift = shift + (end - start);
                }
                if matches!(old.pieces.as_slice(), [Piece::Pause(_)]) {
                    // A new clip boundary can change both silence guards. Require
                    // a strict majority of each interval to overlap, so a nearby
                    // spoken token or a different gap cannot inherit this check.
                    let (a, b) = (from - shift, to - shift);
                    let first = rows.partition_point(|row| row.pieces[0].from() < a);
                    return rows
                        .iter()
                        .enumerate()
                        .skip(first.saturating_sub(1))
                        .take_while(|(_, row)| row.pieces[0].from() < b)
                        .find_map(|(i, row)| {
                            let [Piece::Pause((start, end))] = row.pieces.as_slice() else {
                                return None;
                            };
                            let left = a.max(*start);
                            let right = b.min(*end);
                            if left >= right {
                                return None;
                            }
                            let overlap = right - left;
                            (overlap + overlap > (b - a).max(*end - *start)).then_some(i)
                        });
                }
                let i = rows.partition_point(|r| r.pieces[0].from() < from - shift);
                let new = rows.get(i)?;
                (new.pieces.first()?.from() == from - shift
                    && new.pieces.last()?.to() == to - shift
                    && old.invalid() == new.invalid()
                    && old.text() == new.text())
                .then_some(i)
            })
            .collect()
    }
}

#[derive(Default)]
pub(super) struct Review {
    // One snapshot before the first edit. Discard if the source rows change.
    original: Option<Vec<Row>>,
    undo: Vec<(usize, usize, Vec<Row>)>,
    checks: Option<CheckTerms>,
    segmentation: Option<usize>,
}

impl Review {
    pub(super) fn keep(&mut self, rows: &[Row]) -> bool {
        if self.original.as_deref() == Some(rows) {
            return true;
        }
        self.clear_preview();
        false
    }

    fn clear_preview(&mut self) {
        self.original = None;
        self.undo.clear();
        self.segmentation = None;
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

    /// A rewritten phrase occupies its original source slots even when all
    /// but the first are blank. Both karaoke and Enter need its full span.
    pub(super) fn word_end(&self, index: usize) -> Tick {
        self.pieces[index + 1..]
            .iter()
            .take_while(|piece| matches!(piece, Piece::Said(w) if w.text.trim().is_empty()))
            .last()
            .unwrap_or(&self.pieces[index])
            .to()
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
            let end = self.word_end(i);
            let duration = end.checked_since(from)?.get();
            let offset =
                duration.checked_mul(prefix.chars().count() as i64)? / token.chars().count() as i64;
            let mut at = from + TickDur::new(offset);
            if at <= from || at >= end {
                return None;
            }
            // Retain each source spot on its own side. Only the slot
            // straddling the caret may be shared by both captions.
            let boundary = i + self.pieces[i..].iter().position(|part| part.to() > at)?;
            let mut left = self.clone();
            let mut right = left.pieces.split_off(boundary);
            let Piece::Said(next) = &mut right[0] else {
                return None;
            };
            if at > next.from {
                let mut first = next.clone();
                first.to = at;
                left.pieces.push(Piece::Said(first));
                next.from = at;
            } else {
                at = next.from;
            }
            let Piece::Said(first) = left.pieces.get_mut(i)? else {
                return None;
            };
            first.text = prefix.trim_end().into();
            next.text = suffix.trim_start().into();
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
            a.to = b.to;
            // A corrected phrase can end in blank source slots. Append to
            // the visible token so re-splitting it uses the same duration.
            let Piece::Said(token) = row
                .pieces
                .iter_mut()
                .rev()
                .find(|p| matches!(p, Piece::Said(word) if !word.text.trim().is_empty()))?
            else {
                return None;
            };
            token.text.push_str(&b.text);
            row.pieces.extend_from_slice(&other.pieces[1..]);
        } else {
            row.pieces.extend_from_slice(&other.pieces);
        }
        let offset = row.text().chars().count() - other.text().chars().count();
        row.marks.extend(other.marks.iter().map(|n| offset + n));
        Some(row)
    }
}

// Keep the first spelling of each normalized key for the hit label.
// Built-in and custom terms share the same list, with no positional cutoff.
struct CheckTerms(BTreeMap<String, String>);

impl CheckTerms {
    fn parse(query: &str) -> Self {
        let mut terms = BTreeMap::new();
        for term in query.split([',', '，', '、', ';', '；']).map(str::trim) {
            let key = search_key(term);
            if !key.is_empty() {
                terms.entry(key).or_insert_with(|| term.to_owned());
            }
        }
        Self(terms)
    }

    fn matching(&self, row: &Row) -> impl Iterator<Item = &str> {
        let text = search_key(&row.text());
        self.0
            .iter()
            .filter_map(move |(key, label)| text.contains(key).then_some(label.as_str()))
    }

    fn hits(&self, rows: &[Row]) -> Vec<(Place, Place)> {
        let mut hits = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            if self.matching(row).next().is_some() {
                hits.push(((i, 0), (i, row.pieces.len() - 1)));
            }
        }
        hits
    }
}

const LOCAL_TERMS: &str = "国家级,最高级,世界第一,全网第一,全网最低,百分百有效,包治百病,永久治愈,保证收益,稳赚不赔,零风险,绝对安全,史上最强,第一品牌,独家秘方";

/// Shorten long captions using real word boundaries. The length is a target:
/// never break inside an untimed correction or move a word into another cue.
fn shorten(rows: &[Row], target: usize, language: Option<&str>) -> Option<Vec<Row>> {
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
            let chinese = concat_speech::words::chinese::applies(language, rest.text().chars());
            let scores = sentences::break_scores(
                rest.pieces.iter().map(|p| match p {
                    Piece::Said(w) => w.text.as_str(),
                    Piece::Pause(_) => "",
                }),
                chinese,
            );
            let best = (1..rest.pieces.len())
                .filter_map(|i| Some((i, rest.split(i)?)))
                .filter(|(_, pair)| stop.is_none_or(|end| pair[1].at < end))
                .min_by_key(|(i, pair)| {
                    let left = pair[0].text();
                    let len = left.chars().count();
                    let orphan = len.min(n.saturating_sub(len)) < 2;
                    let score = &scores[*i - 1];
                    (
                        len > target,
                        score.protected,
                        orphan,
                        len.abs_diff(ideal) as i32 * 2 + score.penalty,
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

impl TranscriptPane {
    // Both automatic selectors use the same eligibility as their displayed counts.
    pub(super) fn suggestion_kind(&self, row: &Row) -> Option<usize> {
        if self.needs_listening(row) {
            return None;
        }
        if matches!(row.pieces.as_slice(), [Piece::Pause(_)]) {
            return Some(0);
        }
        match row.suggestion()? {
            Kind::Repeat => Some(1),
            Kind::Hesitation => Some(2),
            Kind::Phrase => None,
        }
    }

    // Compact controls use the reviewed suggestions, including the decision
    // to keep the last take. Only this view offers optional phrases and
    // nonverbal sounds. Select those pieces separately from nearby speech.
    pub(super) fn refresh_fillers(&mut self, doc: &Model) {
        let mut counts = [0; KINDS.len()];
        let mut checked = BTreeSet::new();
        let mut select = |kind, line, range: std::ops::Range<usize>| {
            if let Some(i) = KINDS.iter().position(|&k| k == kind) {
                counts[i] += 1;
                if self.kinds[i] {
                    checked.extend(range.map(|word| (line, word)));
                }
            }
        };
        for (line, row) in self.rows.iter().enumerate() {
            if self.needs_listening(row) {
                continue;
            }
            if let Some(kind) = row.suggestion() {
                select(kind, line, 0..row.pieces.len());
                continue;
            }
            for (i, piece) in row.pieces.iter().enumerate() {
                if let Piece::Said(word) = piece
                    && let Some(kind) = word.filler
                    && (kind == Kind::Phrase
                        || matches!(word.spot.what, transcript::What::Sound(_)))
                {
                    select(kind, line, i..i + 1);
                }
            }
        }
        self.counts = counts;
        // A finished review with no selection still has an empty plan.
        self.fillers = Some(if checked.is_empty() {
            Plan {
                clips: Vec::new(),
                spans: Vec::new(),
            }
        } else {
            strike_rows(
                doc,
                &self.aligned,
                &self.rows,
                |place| checked.contains(&place),
                None,
            )
        });
    }

    // Search the manuscript in reading order, independent of seeking and previous matches.
    pub(super) fn start_search(&mut self, query: String) {
        self.review.checks = None;
        self.query = query;
        self.finds = self.matches();
        self.find = 0;
    }

    fn start_checks(&mut self, input: &str) {
        self.query = if input.trim().is_empty() {
            LOCAL_TERMS.to_owned()
        } else {
            format!("{LOCAL_TERMS},{input}")
        };
        self.review.checks = Some(CheckTerms::parse(&self.query));
        self.finds = self.matches();
        self.find = 0;
    }

    pub(crate) fn split_pending(&self) -> bool {
        self.review
            .segmentation
            .is_some_and(|start| self.review.undo.len() > start)
    }

    pub(crate) fn suggestions_by_kind(&self) -> [i32; 3] {
        let mut counts = [0; 3];
        for kind in self.rows.iter().filter_map(|row| self.suggestion_kind(row)) {
            counts[kind] += 1;
        }
        counts
    }

    pub(super) fn select_suggestions(&mut self, mask: usize) {
        self.selected = None;
        self.checked = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, row)| {
                let kind = self.suggestion_kind(row)?;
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
        let Some(checks) = &self.review.checks else {
            return String::new();
        };
        let Some(((i, _), _)) = self.finds.get(self.find) else {
            return String::new();
        };
        checks
            .matching(&self.rows[*i])
            .collect::<Vec<_>>()
            .join("、")
    }

    pub(super) fn retained_suggestions(&self, rows: &[Row]) -> BTreeSet<usize> {
        self.checked
            .iter()
            .filter_map(|&old| {
                let row = self.rows.get(old)?;
                let index = rows.partition_point(|r| r.at < row.at);
                let next = rows.get(index)?;
                (next.at == row.at && next.pieces == row.pieces).then_some(index)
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
            if !row.invalid() && self.checked.len() != 1 {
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
                    if self.needs_listening(row) {
                        t("transcript.listenFirst")
                    } else {
                        t("transcript.silence")
                    },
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
        self.removed
            .step
            .zip(self.of)
            .and_then(|key| self.removed.batches.get(&key))
            .map_or(&[], Vec::as_slice)
    }

    pub(crate) fn manuscript_text(&self) -> String {
        self.rows
            .iter()
            .map(Row::text)
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Native TextInput selects one UTF-8 range per row. Show the active
    /// occurrence on its line and the first occurrence on each other line.
    /// Fuzzy or cross-line hits may seek but must never enable replacement.
    pub(crate) fn search_spans(&self) -> (Vec<i32>, usize, i32, usize) {
        if self.query.trim().is_empty() || self.review.checks.is_some() {
            return (Vec::new(), 0, -1, 0);
        }
        let mut active = -1;
        let mut count = 0;
        let starts = self
            .rows
            .iter()
            .enumerate()
            .map(|(i, row)| {
                let matches = occurrences(&row.text(), &self.query);
                let current = self
                    .find
                    .checked_sub(count)
                    .and_then(|index| matches.get(index));
                if current.is_some() {
                    active = i as i32;
                }
                count += matches.len();
                current
                    .or(matches.first())
                    .map_or(-1, |offset| *offset as i32)
            })
            .collect();
        (starts, self.query.len(), active, count)
    }
    pub(crate) fn can_undo_review(&self) -> bool {
        !self.review.undo.is_empty()
    }
    pub(crate) fn checked_terms(&self) -> impl Iterator<Item = usize> + '_ {
        self.finds.iter().map(|(p, _)| p.0)
    }
    pub(super) fn matches(&self) -> Vec<(Place, Place)> {
        if let Some(checks) = &self.review.checks {
            checks.hits(&self.rows)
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
    // Row trash never adds to the user's pending batch. The undo snapshot
    // remembers the checkboxes that were visible before pressing the button.
    fn cut_row(&mut self, line: usize, input: &str, studio: &mut Studio) {
        if self.review.segmentation.is_some()
            || self.rows.get(line).is_none_or(|row| row.text() != input)
        {
            return;
        }
        let checked = std::mem::replace(&mut self.checked, BTreeSet::from([line]));
        let selected = self.selected.take();
        let plan = self.strike(studio.committed());
        let spans = plan.spans.clone();
        if self.make(Some(plan), studio) {
            if let Some(cut) = self.before_cut.as_mut() {
                cut.checked = checked;
                self.checked = cut.remaining_checks(&self.rows, &spans);
                self.saving = seconds(self.strike(studio.committed()).saved());
            }
            if let Some(&(edge, _)) = spans.first() {
                studio.seek(doc_view::secs(edge) as f32);
            }
        } else {
            self.checked = checked;
            self.selected = selected;
        }
    }

    /// A reading tail can outlast the audio cut by a fraction of a second.
    /// Remove only a matching, generated cue whose entire speech is cut.
    pub(super) fn cut_command(&self, doc: &Model, command: Command) -> Command {
        let Command::CutOut { spans, .. } = &command else {
            return command;
        };
        if self.selected.is_some() || self.checked.len() != 1 {
            return command;
        }
        let Some(row) = self.checked.first().and_then(|&i| self.rows.get(i)) else {
            return command;
        };
        let Some(first) = row.speech() else {
            return command;
        };
        let Some(seq) = doc_view::showing(doc) else {
            return command;
        };
        let mut matches = doc
            .lanes
            .index()
            .of(seq)
            .filter(|(lane, _)| {
                manuscript::review_lane(doc, *lane)
                    && doc.lanes.get(*lane).is_some_and(|l| l.visible)
            })
            .flat_map(|(lane, _)| doc.items.index().on_lane(lane))
            .filter(|(_, start, _)| *start == row.at);
        let Some((id, start, _)) = matches.next() else {
            return command;
        };
        if matches.next().is_some() {
            return command;
        }
        let Some(item) = doc.items.get(id) else {
            return command;
        };
        if item.heard.is_none_or(|heard| heard.clip != first.spot.clip) || item.offset != Tick::ZERO
        {
            return command;
        }
        let Some(title) = doc_view::title(item) else {
            return command;
        };
        if title.content != row.text()
            || title.words.is_empty()
            || !title.words.iter().all(|word| {
                let mid = start + (doc_view::tick((word.start + word.end) * 0.5) - Tick::ZERO);
                spans.iter().any(|&(a, b)| a <= mid && mid < b)
            })
        {
            return command;
        }
        Command::Batch {
            commands: vec![
                Command::RemoveClips {
                    items: vec![id],
                    ripple: false,
                },
                command,
            ],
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
        let checked_slots: BTreeSet<_> = self
            .checked
            .iter()
            .filter_map(|&i| self.rows.get(i))
            .flat_map(|row| {
                row.pieces
                    .iter()
                    .map(move |p| (p.from(), p.to(), row.invalid()))
            })
            .collect();
        match action {
            24 => return self.cut_row(line, &input, studio),
            22 => {
                if self.removed.step
                    == studio
                        .session
                        .as_ref()
                        .and_then(|s| s.undo_revisions().next())
                    && self.of == doc_view::showing(studio.committed())
                    && let Some(&(edge, _)) = self.removed_rows().get(line)
                {
                    // A removed cue has no editable title at the ripple point.
                    self.selected = None;
                    studio.selection.clear();
                    studio.seek(doc_view::secs(edge) as f32);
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
                if self.review.undo.is_empty() || self.review.original.as_ref() == Some(&self.rows)
                {
                    self.review.clear_preview();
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
                self.start_checks(&input);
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
                    14 => shorten(&self.rows, word, language(studio).as_deref()),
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
        let mut relaid = false;
        if (self.review.segmentation.is_none() || action == 18)
            && let Some(before) = self.review.original.as_ref()
        {
            studio.flush_commit();
            let command = self.of.and_then(|seq| {
                manuscript::sync(
                    studio.committed(),
                    seq,
                    before,
                    &self.rows,
                    &self.caption_ends,
                )
            });
            if let Some(command) = command {
                // In-place title edits do not create an item ID. The
                // committed document is authoritative for all command types.
                // A glyph can be clicked in another row without selecting it first.
                // Capture that caption in the undo step, not the previous inspector target.
                if action == 10
                    && let Some(row) = before.get(line)
                {
                    self.show_caption(studio, row, row.at, Some(word));
                }
                let prior = studio.session.as_ref().map(|s| s.document());
                studio.apply(command);
                if prior.is_some_and(|prior| {
                    studio
                        .session
                        .as_ref()
                        .is_some_and(|s| !Document::ptr_eq(&prior, &s.document()))
                }) {
                    self.review.clear_preview();
                    self.match_script = true;
                    self.lay(studio);
                    relaid = true;
                    // Enter leaves the caret's suffix selected. Follow its
                    // committed time and title, as on the reference timeline.
                    let focus = line + usize::from(action == 23);
                    if matches!(action, 1 | 5 | 23)
                        && let Some(row) = self.rows.get(focus)
                    {
                        self.show_caption(studio, row, row.at, None);
                    }
                }
            } else {
                studio.notify(&t("transcript.protectedCaptions"), true);
            }
            if !relaid {
                // Keep an uncommitted split dialog editable on rejection.
                if self.review.segmentation.is_some() {
                    return;
                }
                if let Some(original) = self.review.original.take() {
                    self.rows = original;
                }
                self.review.undo.clear();
            }
        }
        if !relaid {
            self.refresh_fillers(studio.committed());
        }
        self.laid += 1;
        self.selected = None;
        self.checked = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, row)| {
                row.pieces
                    .iter()
                    .all(|p| checked_slots.contains(&(p.from(), p.to(), row.invalid())))
                    .then_some(i)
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
        'ぁ'..='ヿ' | 'ｦ'..='ﾟ' | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}')
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_spans_follow_the_active_occurrence_in_utf8_bytes() {
        let mut pane = TranscriptPane {
            rows: super::super::tests::rows(),
            query: "今天".into(),
            find: 1,
            ..Default::default()
        };
        pane.rows[1] = pane.rows[1].corrected("今天今天").unwrap();
        pane.rows[3] = pane.rows[3].corrected("AI今天").unwrap();
        let (starts, len, line, count) = pane.search_spans();
        assert_eq!((len, line, count), (6, 1, 3));
        assert_eq!((starts[1], starts[2], starts[3]), (6, -1, 2));
        pane.find = 2;
        assert_eq!(pane.search_spans().0[1], 0);
        pane.start_search("今天".into());
        assert_eq!(pane.find_of(), Some((1, 3)));
        assert_eq!(pane.search_spans().0[1], 0);
        pane.query = "，".into();
        pane.rows[1] = pane.rows[1].corrected("今天，今天").unwrap();
        pane.find = 0;
        pane.finds = pane.matches();
        assert_eq!(pane.find_of(), Some((1, 1)));
        assert_eq!(pane.search_spans().0[1], 6);
        pane.start_checks("");
        assert!(pane.search_spans().0.is_empty());
    }

    #[test]
    fn checks_find_and_label_late_unique_terms_without_counting_punctuation() {
        let mut pane = TranscriptPane {
            rows: super::super::tests::rows(),
            ..Default::default()
        };
        pane.rows[1] = pane.rows[1].corrected("學習筆記").unwrap();
        for count in [85, 86] {
            let mut input = (1..count)
                .map(|i| format!("词{i}"))
                .collect::<Vec<_>>()
                .join(",");
            input.push_str("，学习");
            pane.start_checks(&input);
            assert_eq!(pane.find_of(), Some((1, 1)));
            assert_eq!(pane.current_terms(), "学习");

            pane.start_checks(&format!("！！、。；{input},學習;学-习"));
            assert_eq!(pane.find_of(), Some((1, 1)));
            assert_eq!(pane.current_terms(), "学习");
        }
        pane.start_search("學習".into());
        assert!(pane.current_terms().is_empty());
    }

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
            CheckTerms::parse(LOCAL_TERMS)
                .hits(&[rows[1].corrected("稳赚不赔").unwrap()])
                .len(),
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
        let traditional = [rows[1].corrected("全網第一").unwrap()];
        assert_eq!(CheckTerms::parse(LOCAL_TERMS).hits(&traditional).len(), 1);
        assert_eq!(
            manuscript::align(&traditional, "全网第一！").unwrap()[0].text(),
            "全网第一！"
        );
        assert_eq!(traditional[0].text(), "全網第一");
        assert_eq!(
            CheckTerms::parse("其他，文稿,文稿").hits(&rows),
            vec![((1, 0), (1, 1))]
        );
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
    fn edited_phrase_splits_across_original_audio_slots_and_keeps_marks() {
        let mut row = super::super::tests::rows()[1]
            .corrected("新的文稿")
            .unwrap();
        row.marks.insert(3);
        assert_eq!(row.word_end(0), doc_view::tick(1.9));
        let split = row.split_at_caret("新的文".len()).unwrap();
        assert_eq!(split[0].text(), "新的文");
        assert_eq!(split[1].text(), "稿");
        assert_eq!(split[1].marks, BTreeSet::from([0]));
        assert_eq!(split[1].at, doc_view::tick(1.675));
        assert_eq!(split[0].pieces.last().unwrap().to(), split[1].at);
        assert_eq!(split[1].pieces[0].to(), doc_view::tick(1.9));
        let again = split[0].split_at_caret("新".len()).unwrap();
        assert_eq!(again[1].at, doc_view::tick(1.225));
        let rejoined = again[0].join(&again[1]).unwrap().join(&split[1]).unwrap();
        assert_eq!(rejoined, row);
        assert_eq!(rejoined.split_at_caret("新的文".len()).unwrap(), split);
        let gap = row.split_at_caret("新的".len()).unwrap();
        assert_eq!(gap[1].at, row.pieces[1].from());
    }

    use manuscript::tests::{reopen, source_project};

    type History = concat_doc::History<Model, Command, ()>;

    fn commit(history: &mut History, command: Command) {
        let outcome =
            concat_doc::commands::run(history.current(), &command, concat_doc::Origin(0)).unwrap();
        history
            .record(
                outcome.commit.unwrap(),
                concat_doc::Entry::new(vec![command], (), ()),
            )
            .unwrap();
    }

    fn record(doc: &Document<Model>, command: Command) -> History {
        let mut history = History::new(doc.clone(), Default::default());
        commit(&mut history, command);
        history
    }

    fn publish(doc: &Document<Model>, seq: SequenceId, rows: &[Row]) -> Document<Model> {
        let command = manuscript::publish(doc.tables(), seq, rows, &BTreeMap::new()).unwrap();
        reopen(&made(doc, &command).unwrap().0)
    }

    fn reviewed_speech(doc: &Model, tokens: [&str; 3], filler: Option<Kind>) -> TranscriptPane {
        let seq = doc_view::showing(doc).unwrap();
        let (_, source) = transcript::clips(doc, seq)[0];
        let mut known = cut_tests::speech_facts(&[1.0, 1.4, 1.8]);
        let said = Arc::make_mut(known.said.as_mut().unwrap());
        for (word, text) in said.words.iter_mut().zip(tokens) {
            word.text = text.into();
        }
        if let Some(kind) = filler {
            known.fillers = [fillers::Filler {
                kind,
                words: 1..2,
                cut: (1.4, 1.8),
            }]
            .into();
        }
        let aligned = Facts::from([(source, known)]);
        let lines = transcript::lines(doc, seq, &aligned);
        let mut rows = sentences::lay(&lines, &[], &[], None);
        invalid::isolate(&mut rows);
        TranscriptPane {
            rows,
            lines,
            aligned,
            ..Default::default()
        }
    }

    #[test]
    fn automatic_categories_never_promote_a_review_only_gap_to_a_cut() {
        let opened = source_project();
        let doc = opened.document.tables();
        let seq = doc_view::showing(doc).unwrap();
        let clip = transcript::clips(doc, seq)[0].0;
        let rows = super::super::tests::rows();
        let pause = |i: usize| (rows[i].pieces[0].from(), rows[i].pieces[0].to());
        let (trusted, masked) = (pause(0), pause(2));
        let plan = |span| {
            Some(Plan {
                clips: vec![clip],
                spans: vec![span],
            })
        };
        let mut pane = TranscriptPane {
            rows,
            pauses: plan(trusted),
            review_pauses: plan(masked),
            ..Default::default()
        };
        assert_eq!(pane.suggestions_by_kind(), [1, 0, 0]);
        for mask in [1, 7] {
            pane.toggle_row(2);
            pane.toggle_row(2);
            pane.select_suggestions(mask);
            assert_eq!(pane.checked, pane.invalid_indices());
            let plan = pane.strike(doc);
            assert_eq!(plan.spans, [trusted]);
            let restored = record(&opened.document, plan.command().unwrap())
                .undo()
                .unwrap()
                .document;
            pane.select_suggestions(mask);
            assert_eq!(pane.strike(restored.tables()).spans, [trusted]);
        }
        pane.rows.remove(0);
        pane.pauses.as_mut().unwrap().spans.clear();
        assert_eq!(pane.suggestions_by_kind(), [0, 0, 0]);
        pane.select_suggestions(7);
        assert!(pane.strike(doc).command().is_none());
        pane.toggle_row(1);
        assert_eq!(pane.strike(doc).spans, [masked]);
    }

    #[test]
    fn compact_phrase_is_opt_in_and_never_takes_the_rest_of_its_sentence() {
        let opened = source_project();
        let doc = opened.document.tables();
        let mut pane = reviewed_speech(doc, ["大家", "那个", "好"], Some(Kind::Phrase));
        pane.refresh_fillers(doc);
        assert_eq!(pane.counts, [0, 0, 1]);
        assert!(pane.fillers.take().unwrap().command().is_none());
        assert_eq!(pane.suggestions_by_kind(), [0, 0, 0]);
        pane.kinds = KINDS.map(|k| k == Kind::Phrase);
        pane.refresh_fillers(doc);
        assert_eq!(
            pane.fillers.take().unwrap().spans,
            [(doc_view::tick(1.4), doc_view::tick(1.8))]
        );
    }

    fn three_cues(doc: &Model) -> (TranscriptPane, Vec<Row>) {
        let pane = reviewed_speech(doc, ["甲", "乙", "丙"], None);
        assert_eq!(pane.rows.len(), 1);
        let mut rows = pane.rows[0].split(1).unwrap();
        let tail = rows.pop().unwrap();
        rows.extend(tail.split(1).unwrap());
        (pane, rows)
    }

    #[test]
    fn consecutive_joins_commit_once_and_reject_a_conflicting_third_look() {
        let doc = source_project().document;
        let seq = doc_view::showing(&doc).unwrap();
        let (_, rows) = three_cues(&doc);
        let native = publish(&doc, seq, &rows);
        let joined = [rows[0].join(&rows[1]).unwrap().join(&rows[2]).unwrap()];
        let sync = |model: &Model| manuscript::sync(model, seq, &rows, &joined, &BTreeMap::new());
        let mut history = record(&native, sync(&native).unwrap());
        assert!(history.undo().unwrap().document.same_content(&native));
        let merged = reopen(&history.redo().unwrap().document);
        let mut restored = rows.clone();
        manuscript::restore(&merged, seq, &mut restored);
        assert_eq!(restored, joined);
        let (third, _) = native
            .items
            .iter()
            .find(|(_, item)| native.is_caption(item) && item.start == rows[2].at)
            .unwrap();
        let (styled, _) = made(
            &native,
            &Command::UpdateClip {
                item: third,
                patch: concat_doc::commands::ItemPatch {
                    opacity: Some(0.5),
                    ..Default::default()
                },
            },
        )
        .unwrap();
        assert!(sync(&styled).is_none());
    }

    #[test]
    fn removing_only_a_title_keeps_uncovered_speech_out_of_the_previous_cut() {
        let opened = source_project();
        let doc = opened.document.tables();
        let seq = doc_view::showing(doc).unwrap();
        let (mut pane, rows) = three_cues(doc);
        let native = publish(&opened.document, seq, &rows);
        let model = native.tables();
        let mut titles = model
            .items
            .iter()
            .filter(|(_, item)| model.is_caption(item));
        let lane = titles.next().unwrap().1.lane;
        let mut titles = model.items.index().on_lane(lane).map(|(id, _, _)| id);
        let first = titles.next().unwrap();
        let middle = titles.next().unwrap();
        // An intentional native merge does extend the first cue over both spots.
        let merge = Command::EditCaptions {
            edits: vec![concat_doc::commands::CaptionEdit::Merge { item: first }],
        };
        let merged = reopen(&made(&native, &merge).unwrap().0);
        let mut joined = pane.rows.clone();
        manuscript::restore(merged.tables(), seq, &mut joined);
        assert_eq!(joined.len(), 2);
        assert_eq!(plain(&joined[0].text()), "甲乙");
        assert_eq!(joined[0].pieces.len(), 2);
        let (trimmed, _) = made(
            &native,
            &Command::RemoveClips {
                items: vec![middle],
                ripple: false,
            },
        )
        .unwrap();
        let reopened = reopen(&trimmed);
        let active = reopened.tables();
        let lines = transcript::lines(active, seq, &pane.aligned);
        pane.rows = sentences::lay(&lines, &[], &[], None);
        manuscript::restore(active, seq, &mut pane.rows);
        assert_eq!(pane.rows, rows);
        pane.checked.insert(0);
        let plan = pane.strike(active);
        assert!(!plan.spans.is_empty());
        assert!(plan.spans.iter().all(|&(_, end)| end <= rows[1].at));
        let cut = cut_tests::cut_and_reopen(reopened, plan);
        let words: Vec<_> = transcript::lines(cut.tables(), seq, &pane.aligned)
            .into_iter()
            .flat_map(|line| line.words)
            .map(|word| word.text)
            .collect();
        assert_eq!(words, ["乙", "丙"]);
    }

    #[test]
    fn compact_fillers_follow_corrected_speech_through_undo_redo_and_reopen() {
        let opened = source_project();
        let doc = opened.document.tables();
        let seq = doc_view::showing(doc).unwrap();
        let mut pane = reviewed_speech(doc, ["大家", "嗯", "好"], Some(Kind::Hesitation));
        let original = pane.rows.clone();
        let native = publish(&opened.document, seq, &original);
        let mut revised = original.clone();
        revised[1] = original[1].corrected("真").unwrap();
        let command =
            manuscript::sync(native.tables(), seq, &original, &revised, &BTreeMap::new()).unwrap();
        let mut history = record(&native, command);
        pane.kinds = KINDS.map(|k| k == Kind::Hesitation);
        let mut check = |document: &Document<Model>, corrected: bool| {
            let reopened = reopen(document);
            let active = reopened.tables();
            pane.rows.clone_from(&original);
            manuscript::restore(active, seq, &mut pane.rows);
            assert_eq!(pane.rows[1].text(), if corrected { "真" } else { "嗯" });
            pane.refresh_fillers(active);
            pane.select_suggestions(4);
            assert_eq!(pane.counts, [usize::from(!corrected), 0, 0]);
            let compact = pane.fillers.clone().unwrap();
            assert_eq!(compact, pane.strike(active));
            assert_eq!(compact.command().is_none(), corrected);
        };
        check(history.current(), true);
        check(&history.undo().unwrap().document, false);
        check(&history.redo().unwrap().document, true);
    }

    #[test]
    fn inserted_characters_stay_inside_both_captions_after_reopen_and_split() {
        let doc = source_project().document;
        let seq = doc_view::showing(&doc).unwrap();
        let original = reviewed_speech(&doc, ["甲", "乙", "丙"], None).rows;
        let native = publish(&doc, seq, &original);
        for text in ["新甲乙丙", "甲新乙丙", "甲乙丙新"] {
            let corrected = [original[0].corrected(text).unwrap()];
            let command =
                manuscript::sync(&native, seq, &original, &corrected, &BTreeMap::new()).unwrap();
            let saved = reopen(&made(&native, &command).unwrap().0);
            let mut rows = original.clone();
            manuscript::restore(&saved, seq, &mut rows);
            assert_eq!(rows, corrected);
            let split = rows[0].split_at_caret("甲新".len()).unwrap();
            let command = manuscript::sync(&saved, seq, &rows, &split, &BTreeMap::new()).unwrap();
            let divided = reopen(&made(&saved, &command).unwrap().0);
            let mut count = 0;
            for (_, item) in divided
                .items
                .iter()
                .filter(|(_, item)| divided.is_caption(item))
            {
                let title = doc_view::title(item).unwrap();
                assert_eq!(title.words.len(), 2);
                let duration = seconds(item.end().unwrap() - item.start);
                for word in &title.words {
                    assert!(
                        word.start >= 0. && word.start < word.end && word.end <= duration + 1e-8
                    );
                }
                count += 1;
            }
            assert_eq!(count, 2);
        }
    }

    #[test]
    fn split_word_survives_native_save_and_only_selected_half_is_cut() {
        let opened = source_project();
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
        let original = std::slice::from_ref(&row);
        let end = row.pieces.last().unwrap().to() + TickDur::from_millis(180).unwrap();
        let spans = BTreeMap::from([(row.at, end)]);
        let publish = manuscript::publish(doc, seq, original, &spans).unwrap();
        let (native, _) = made(&opened.document, &publish).unwrap();
        let mut history = History::new(native, Default::default());
        let bounds = |d: &Document<Model>| {
            let saved = concat_doc::file::write(d);
            let reopened = concat_doc::file::read(saved.as_bytes()).unwrap();
            timing::caption_ends(reopened.document.tables(), seq, &[], &Facts::new(), false)
        };
        let divided = BTreeMap::from([(row.at, split[1].at), (split[1].at, end)]);
        let mut apply = |before: &[Row], after: &[Row]| {
            let doc = history.current();
            let command = manuscript::sync(doc.tables(), seq, before, after, &bounds(doc)).unwrap();
            commit(&mut history, command);
            bounds(history.current())
        };
        assert_eq!(apply(original, &split), divided);
        let merged = split[0].join(&split[1]).unwrap();
        assert_eq!(apply(&split, &[merged]), spans);
        assert_eq!(bounds(&history.undo().unwrap().document), divided);
        assert_eq!(bounds(&history.undo().unwrap().document), spans);
        assert_eq!(bounds(&history.redo().unwrap().document), divided);
        assert_eq!(bounds(&history.redo().unwrap().document), spans);
        let command = manuscript::publish(doc, seq, &split, &BTreeMap::new()).unwrap();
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
    fn unchecked_neighbour_cut_keeps_the_same_pause_with_a_new_safety_margin() {
        let original = super::super::tests::rows();
        let mut remaining = original.clone();
        let cut = CutReview {
            original,
            checked: BTreeSet::from([0]),
            removed: Vec::new(),
        };
        let edge = [(doc_view::tick(1.), doc_view::tick(2.))];
        remaining[0].pieces = vec![Piece::Pause((Tick::ZERO, doc_view::tick(0.8)))];
        assert_eq!(cut.remaining_checks(&remaining, &edge), BTreeSet::from([0]));
        remaining[0].pieces = vec![Piece::Pause((doc_view::tick(0.22), doc_view::tick(0.87)))];
        assert_eq!(cut.remaining_checks(&remaining, &edge), BTreeSet::from([0]));
        remaining[0].pieces = vec![Piece::Pause((Tick::ZERO, doc_view::tick(0.3)))];
        assert!(cut.remaining_checks(&remaining, &edge).is_empty());
        assert!(
            cut.remaining_checks(&remaining, &[(Tick::ZERO, doc_view::tick(1.))])
                .is_empty()
        );
    }

    #[test]
    fn row_trash_preserves_checked_speech_and_pause_after_ripple_only_if_unchanged() {
        let original = super::super::tests::rows();
        let mut remaining = original.clone();
        remaining.remove(2);
        let shift = doc_view::tick(4.9) - doc_view::tick(2.0);
        remaining[2].at -= shift;
        for part in &mut remaining[2].pieces {
            let Piece::Said(word) = part else { panic!() };
            word.from -= shift;
            word.to -= shift;
        }
        let cut = CutReview {
            original,
            checked: BTreeSet::from([0, 2, 3]),
            removed: Vec::new(),
        };
        let spans = [(doc_view::tick(2.0), doc_view::tick(4.9))];
        assert_eq!(
            cut.remaining_checks(&remaining, &spans),
            BTreeSet::from([0, 2])
        );
        remaining[2] = remaining[2].corrected("different take").unwrap();
        assert_eq!(
            cut.remaining_checks(&remaining, &spans),
            BTreeSet::from([0])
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
    fn deleted_rows_follow_two_native_cuts_undo_redo_and_branching() {
        let doc = source_project().document;
        let seq = doc_view::showing(&doc).unwrap();
        let item = transcript::clips(&doc, seq)[0].0;
        let mut history = History::new(doc, Default::default());
        let mut pane = TranscriptPane::default();
        for (index, start) in [(0, 0.), (2, 2.)] {
            let spans = vec![(doc_view::tick(start), doc_view::tick(start + 0.5))];
            pane.rows = super::super::tests::rows();
            pane.checked = BTreeSet::from([index]);
            let mut cut = pane.capture_cut(&spans).unwrap();
            commit(
                &mut history,
                Command::CutOut {
                    items: vec![item],
                    spans,
                },
            );
            pane.removed.record(
                history.undo_steps().map(|s| s.after().revision()),
                seq,
                &mut cut,
            );
        }
        let mut check = |history: &History, at: Option<f64>| {
            pane.lay_document(
                history.current(),
                None,
                history.next_undo().map(|s| s.after().revision()),
            );
            assert_eq!(
                pane.removed_rows().first().map(|r| r.0),
                at.map(doc_view::tick)
            );
        };
        check(&history, Some(2.));
        history.undo().unwrap();
        check(&history, Some(0.));
        history.undo().unwrap();
        check(&history, None);
        history.redo().unwrap();
        check(&history, Some(0.));
        history.redo().unwrap();
        check(&history, Some(2.));
        history.undo().unwrap();
        commit(&mut history, Command::AddTrack { bottom: true });
        check(&history, None);
        assert!(!history.can_redo());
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
    fn layout_and_shortening_keep_the_same_traditional_quantity_intact() {
        let source = "今天收到兩條新的消息";
        let line = Line {
            words: source
                .chars()
                .enumerate()
                .map(|(i, ch)| super::super::tests::word(i, 1.0 + i as f64 * 0.4, &ch.to_string()))
                .collect(),
        };
        let laid = sentences::lay(std::slice::from_ref(&line), &[], &[], None);
        let row = Row {
            at: line.words[0].from,
            pieces: line.words.into_iter().map(Piece::Said).collect(),
            marks: BTreeSet::new(),
        };
        let shortened = shorten(&[row], 8, None).unwrap();
        for rows in [laid, shortened] {
            assert!(rows.len() > 1);
            assert_eq!(rows.iter().map(Row::text).collect::<String>(), source);
            assert!(rows.iter().any(|row| row.text().contains("兩條")));
        }
    }

    #[test]
    fn split_keeps_compounds_whole_without_changing_the_transcript() {
        let mut row = super::super::tests::rows()[1].clone();
        let Piece::Said(word) = row.pieces[0].clone() else {
            panic!()
        };
        let original = "午后走进公园再去看花";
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
        let lines = shorten(&[row], 8, None).unwrap();
        assert!(lines.iter().any(|r| r.text().contains("公园")));
        assert_eq!(lines.iter().map(Row::text).collect::<String>(), original);
    }

    #[test]
    fn automatic_splits_preserve_pauses_words_and_highlights() {
        let mut rows = super::super::tests::rows();
        rows[3].marks.insert(9);
        let out = shorten(&rows, 8, None).unwrap();
        assert_eq!(out.len(), 5);
        assert_eq!(out[..3], rows[..3]);
        assert_eq!(out[3].join(&out[4]), Some(rows[3].clone()));
        assert!(shorten(&out, 8, None).is_none());
        assert!(shorten(&rows, 0, None).is_none());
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
