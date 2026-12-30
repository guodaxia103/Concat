// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Jareer Abdullah and Concat contributors

//! Proofreading before explicit publication to native captions. A text edit never creates word timings or writes
//! the recording. Only explicit cuts change the timeline.
use super::*;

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
        // A correction supersedes the recognizer's deletion suggestion.
        for piece in &mut row.pieces {
            if let Piece::Said(w) = piece {
                w.filler = None;
            }
        }
        // Retain word boundaries on same-length corrections.
        let old = self.text();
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

    fn join(&self, other: &Row) -> Option<Self> {
        if self.speech()?.spot.clip != other.speech()?.spot.clip
            || other.at <= self.at
            || doc_view::secs(other.at) - doc_view::secs(self.pieces.last()?.to()) > 0.8
            || self.pieces.len() + other.pieces.len() > 64
        {
            return None;
        }
        let mut row = self.clone();
        row.pieces.extend_from_slice(&other.pieces);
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
                    let penalty = sentences::phrase_cost(&left, &pair[1].text()).round() as i32;
                    (
                        len > target,
                        protected[*i - 1],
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
        for (pos, hit) in text.match_indices(query) {
            if current.is_none_or(|n| n == index) {
                result.push_str(&text[from..pos]);
                result.push_str(input.trim());
                from = pos + hit.len();
            }
            index += 1;
        }
        if from > 0 {
            result.push_str(&text[from..]);
            *row = row.corrected(&result)?;
        }
    }
    (out != rows).then_some(out)
}

impl TranscriptPane {
    pub(crate) fn manuscript_text(&self) -> String {
        let mut text = String::new();
        for row in &self.rows {
            if let Some(Piece::Pause((a, b))) = row.pieces.first() {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&format!("[{:.1}s] ", self.pause_length(*a, *b)));
            } else {
                if !text.is_empty() && !text.ends_with(' ') {
                    text.push_str(" ｜ ");
                }
                text.push_str(&row.text().replace('｜', "|"));
            }
        }
        text
    }
    fn correct_manuscript(&self, input: &str) -> Option<Vec<Row>> {
        // Match each pause to its original position; it must never turn into
        // subtitle text, nor move another line onto a different time span.
        let mut chunks = input.split(['｜', '\n']).map(str::trim);
        let mut out = self.rows.clone();
        let mut carry = None;
        for row in &mut out {
            if let Some(Piece::Pause((a, b))) = row.pieces.first() {
                let label = format!("[{:.1}s]", self.pause_length(*a, *b));
                let after = chunks.next()?.strip_prefix(&label)?.trim();
                carry = (!after.is_empty()).then_some(after);
                continue;
            }
            let part = carry.take().or_else(|| chunks.next())?;
            if part.split_once("s]").is_some_and(|(prefix, _)| {
                prefix
                    .rsplit_once('[')
                    .is_some_and(|(_, value)| value.parse::<f64>().is_ok())
            }) {
                return None;
            }
            if row.text().replace('｜', "|") != part {
                *row = row.corrected(part)?;
            }
        }
        (carry.is_none() && chunks.next().is_none() && out != self.rows).then_some(out)
    }

    pub(crate) fn exact_matches(&self) -> usize {
        if self.query.trim().is_empty() || self.review.checking {
            return 0;
        }
        self.rows
            .iter()
            .map(|row| row.text().matches(&self.query).count())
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
                    for _ in row.text().matches(&self.query) {
                        hits.push(((i, 0), (i, row.pieces.len() - 1)));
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
                return;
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
            3 | 7 | 8 | 9 | 14 => {
                let next = match action {
                    14 => shorten(&self.rows, word),
                    8 => manuscript::align(&self.rows, &input).filter(|v| v != &self.rows),
                    9 => self.correct_manuscript(&input),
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
                        9 => t("transcript.lineMismatch"),
                        14 => t("transcript.noBreak"),
                        _ => t("transcript.noReviewChange"),
                    };
                    studio.notify(&message, false);
                    return;
                };
                let count = self.rows.len();
                self.review.change(&mut self.rows, 0, count, next);
                studio.notify(&t("transcript.staged"), false);
            }
            11 => {
                let Some(command) = self
                    .of
                    .and_then(|seq| manuscript::publish(studio.committed(), seq, &self.rows))
                else {
                    studio.notify(&t("transcript.noReviewChange"), true);
                    return;
                };
                if studio.apply(command).is_some() {
                    self.review = Review::default();
                    self.match_script = true;
                    self.lay(studio);
                    studio.notify(&t("transcript.published"), false);
                }
                return;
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
            12 => {
                if let Some(original) = self.review.original.take() {
                    self.rows = original;
                    self.review.undo.clear();
                } else {
                    return;
                }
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
                if action == 10 {
                    studio.seek(doc_view::secs(row.at) as f32);
                }
                self.review.change(&mut self.rows, line, count, new);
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
        self.find = self.find.min(self.finds.len().saturating_sub(1));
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
        let text = pane.manuscript_text().replace("So, we", "Hello");
        let edited = pane.correct_manuscript(&text).unwrap();
        assert_eq!(edited[1].text(), "Hello");
        assert_eq!(edited[2], pane.rows[2]);
        assert!(pane.correct_manuscript(&text.replace(']', "")).is_none());
        assert!(
            pane.correct_manuscript(&format!("{text} ｜ extra"))
                .is_none()
        );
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
