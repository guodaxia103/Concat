// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Jareer Abdullah and Concat contributors
//! Sentence boundaries for the transcript view. No changes to recorded ASR facts.
use super::*;

/// Convert common Traditional Chinese characters for display in zh-Hans.
/// The document and export data keep the original ASR text and timings.
pub(crate) fn simplify_chinese(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            '帶' => '带',
            '體' => '体',
            '驗' => '验',
            '開' => '开',
            '輯' => '辑',
            '兩' => '两',
            '鐘' => '钟',
            '內' => '内',
            '質' => '质',
            '視' => '视',
            '頻' => '频',
            '當' => '当',
            '錄' => '录',
            '後' => '后',
            '導' => '导',
            '識' => '识',
            '無' => '无',
            '聲' => '声',
            '複' => '复',
            '鍵' => '键',
            '刪' => '删',
            '間' => '间',
            '條' => '条',
            '這' => '这',
            '試' => '试',
            '貼' => '贴',
            '紙' => '纸',
            '動' => '动',
            '樂' => '乐',
            '讓' => '让',
            '輕' => '轻',
            '鬆' => '松',
            '製' => '制',
            '網' => '网',
            '簡' => '简',
            '單' => '单',
            '話' => '话',
            '給' => '给',
            '賽' => '赛',
            '發' => '发',
            '現' => '现',
            '見' => '见',
            '說' => '说',
            '從' => '从',
            '為' => '为',
            '與' => '与',
            '對' => '对',
            '過' => '过',
            '還' => '还',
            '廣' => '广',
            '點' => '点',
            '選' => '选',
            '類' => '类',
            '實' => '实',
            '別' => '别',
            '結' => '结',
            '裝' => '装',
            '嗎' => '吗',
            '號' => '号',
            '頁' => '页',
            '應' => '应',
            '業' => '业',
            '場' => '场',
            '學' => '学',
            '習' => '习',
            _ => ch,
        })
        .collect()
}

/// Use only timed titles in the current sequence. A two-line animated caption
/// often has two starts but one shared end. Ignore duplicate translation layers.
#[derive(Debug, Clone)]
pub(super) struct Hint {
    pub(super) start: Tick,
    pub(super) end: Tick,
    pub(super) text: String,
}

pub(super) fn hints(doc: &Model, sequence: SequenceId) -> Vec<Hint> {
    let mut cues = Vec::new();
    for (lane, _) in doc.lanes.index().of(sequence) {
        if manuscript::review_lane(doc, lane) {
            continue;
        }
        for (id, start, end) in doc.items.index().on_lane(lane) {
            let Some(title) = doc.items.get(id).and_then(|item| doc_view::title(item)) else {
                continue;
            };
            if !title.words.is_empty() {
                let text = plain(&simplify_chinese(&title.content));
                if !text.is_empty() {
                    cues.push(Hint { start, end, text });
                }
            }
        }
    }
    cues.sort_by_key(|cue| (cue.start, cue.end));
    cues.dedup_by(|a, b| a.start == b.start && a.end == b.end && a.text == b.text);
    group(cues)
}

fn group(cues: Vec<Hint>) -> Vec<Hint> {
    let mut stacked: Vec<Hint> = Vec::new();
    for cue in cues {
        if let Some(last) = stacked.last_mut()
            && cue.start > last.start
            && cue.end == last.end
        {
            last.text.push_str(&cue.text);
        } else {
            stacked.push(cue);
        }
    }
    let mut groups: Vec<Hint> = Vec::new();
    for cue in stacked {
        if let Some(last) = groups.last_mut() {
            let gap = doc_view::secs(cue.start) - doc_view::secs(last.end);
            let chars = last.text.chars().count();
            // A short tail, or the label following a numbered heading.
            if (-0.01..=0.12).contains(&gap)
                && ((cue.text.chars().count() <= 4 && chars >= 5 && !last.text.is_ascii())
                    || last.text.starts_with('第'))
                && chars + cue.text.chars().count() <= 14
                && doc_view::secs(cue.end) - doc_view::secs(last.start) < 3.3
            {
                last.text.push_str(&cue.text);
                last.end = cue.end;
                continue;
            }
        }
        groups.push(cue);
    }
    groups
}

/// An anchor must agree with the words *and* be nearby. Do not insert text,
/// split ASR words, or let unrelated on-screen copy dictate the transcript.
fn boundaries(words: &[Placed], hints: &[Hint]) -> BTreeMap<usize, Tick> {
    let mut starts = BTreeMap::new();
    if words.is_empty() || hints.is_empty() {
        return starts;
    }
    let tokens: Vec<_> = words
        .iter()
        .map(|w| plain(&simplify_chinese(&w.text)))
        .collect();
    let mut next = 0;
    let first =
        hints.partition_point(|h| doc_view::secs(h.start) < doc_view::secs(words[0].from) - 0.85);
    for hint in &hints[first..] {
        let at = doc_view::secs(hint.start);
        if at > doc_view::secs(words.last().unwrap().to) + 0.85 {
            break;
        }
        next += words[next..].partition_point(|w| doc_view::secs(w.from) < at - 0.85);
        let mut best: Option<(usize, usize, f64)> = None;
        for i in next..words.len() {
            let delta = doc_view::secs(words[i].from) - at;
            if delta > 0.85 {
                break;
            }
            if delta < -0.85 || tokens[i].is_empty() {
                continue;
            }
            let mut text = String::new();
            for (j, token) in tokens.iter().enumerate().skip(i) {
                text.push_str(token);
                let close_prefix = delta.abs() < 0.25
                    && text.chars().count() >= 2
                    && hint.text.starts_with(&text)
                    && tokens
                        .get(j + 1)
                        .is_none_or(|next| !hint.text[text.len()..].starts_with(next));
                if text == hint.text || close_prefix {
                    if best.is_none_or(|(_, _, d)| delta.abs() < d) {
                        best = Some((i, j + 1, delta.abs()));
                    }
                    break;
                }
                if !hint.text.starts_with(&text) {
                    break;
                }
            }
        }
        if let Some((i, end, _)) = best {
            starts.insert(i, hint.start);
            next = end;
        }
    }
    starts
}

// SenseVoice often emits a single Han character per token. Score the same
// phrase on either side of a cut regardless of the recognizer's token size.
pub(super) fn phrase_cost(before: &str, after: &str) -> f64 {
    let left = |parts: &[&str]| parts.iter().any(|p| before.ends_with(p));
    let right = |parts: &[&str]| parts.iter().any(|p| after.starts_with(p));
    if before.ends_with([
        '的', '与', '和', '在', '把', '被', '为', '从', '让', '给', '将', '又', '或', '第', '这',
        '那',
    ]) || before.ends_with(|c: char| c.is_ascii_digit())
        || after.starts_with([
            '和', '与', '呢', '了', '吗', '吧', '啊', '呀', '的', '地', '得', '，', '。', '！',
            '？',
        ])
        || left(&[
            "可以", "应该", "需要", "只需", "立刻", "正在", "已经", "这个", "这条", "一条", "一种",
            "一个", "一些", "通过", "智能", "自动", "快速",
        ])
        || right(&[
            "中的",
            "里的",
            "上的",
            "下的",
            "一下",
            "一些",
            "一样",
            "起来",
            "下去",
            "时候",
            "之前",
            "之后",
            "你的",
            "我的",
            "我们的",
        ])
    {
        return 6.0;
    }
    if before.ends_with("的话") && after.starts_with(['就', '可', '请', '那']) {
        return -5.0;
    }
    if right(&[
        "即可",
        "然后",
        "所以",
        "但是",
        "如果",
        "接下来",
        "同时",
        "最后",
    ]) {
        return -3.4;
    }
    if before.ends_with(['后', '前', '内', '时'])
        || after.starts_with(['当', '让', '就', '再', '请', '去'])
        || right(&[
            "可以",
            "一起",
            "下面",
            "立即",
            "瞬间",
            "现在",
            "此时",
            "直接",
            "是不是",
        ])
        || left(&["一起", "结束"])
    {
        return -2.3;
    }
    0.0
}

/// Score complete runs, not just the next space. Whisper often places a short
/// pause inside a compound or just before a sentence-final particle. A bounded
/// lookahead keeps a good last line instead of orphaning a word.
fn chinese_breaks(words: &[Placed], pauses: &[(Tick, Tick)]) -> BTreeSet<usize> {
    let tokens: Vec<_> = words
        .iter()
        .map(|w| simplify_chinese(w.text.trim()))
        .collect();
    let protected = concat_speech::words::chinese::protected(tokens.iter().map(String::as_str));
    let text = tokens.concat();
    let mut byte = 0;
    let phrases: Vec<_> = tokens
        .iter()
        .map(|t| {
            byte += t.len();
            let (before, after) = text.split_at(byte);
            // In a long enumeration, keep the leading verb with its objects
            // and avoid stranding the final "等等" or "之类" on its own.
            let tail: String = after
                .chars()
                .take(18)
                .take_while(|c| ('一'..='鿿').contains(c))
                .collect();
            let list = tail.find("等等").or_else(|| tail.find("之类"));
            match list.map(|end| tail[..end].chars().count()) {
                Some(2) => -3.0,
                Some(4..)
                    if ["匹配", "包含", "提供", "添加", "支持", "包括"]
                        .iter()
                        .any(|v| after.starts_with(v)) =>
                {
                    -4.0
                }
                Some(3..) => phrase_cost(before, after) + 2.0,
                _ => phrase_cost(before, after),
            }
        })
        .collect();
    let mut cost = vec![0.0; words.len() + 1];
    let mut end = vec![0; words.len()];
    for start in (0..words.len()).rev() {
        cost[start] = f64::INFINITY;
        let mut chars = 0;
        for i in start..words.len().min(start + 18) {
            let token = &tokens[i];
            chars += token.chars().count();
            let duration = doc_view::secs(words[i].to) - doc_view::secs(words[start].from);
            if i > start && (chars > 16 || duration > 3.6) {
                break;
            }
            let width = chars as f64;
            let mut score = cost[i + 1]
                + 1.0
                + ((width - 9.0) / 5.0).powi(2)
                + ((duration - 1.9) / 1.55).powi(2);
            if chars < 3 {
                score += 2.5;
            }
            let mut mandatory = false;
            if let Some(next) = words.get(i + 1) {
                let right = &tokens[i + 1];
                let gap = doc_view::secs(next.from) - doc_view::secs(words[i].to);
                let pos = pauses.partition_point(|&(a, _)| a < words[i].from);
                mandatory = gap >= 0.4
                    || token.ends_with(['。', '！', '？', '!', '?', '.', '；', ';'])
                    || pauses.get(pos).is_some_and(|&(_, b)| b <= next.from);
                if !mandatory {
                    score += phrases[i];
                    if protected[i] {
                        score += 24.0;
                    }
                    score -= gap.clamp(0.0, 0.25) * 12.0;
                    if gap >= 0.2 {
                        score -= 1.5;
                    }
                    if token.ends_with([',', '，', '：', '、']) {
                        score -= 3.0;
                    }
                    // CTC often extends the last character up to the next onset.
                    // A held syllable can indicate a break even with zero gap.
                    if token.chars().count() == 1
                        && token.starts_with(|c| ('一'..='鿿').contains(&c))
                        && !concat_speech::words::chinese::hesitation(right)
                    {
                        let onset = doc_view::secs(next.from) - doc_view::secs(words[i].from);
                        // A held step number at the beginning of a clause is
                        // often a spoken heading. Leave ordinary compounds intact.
                        if token == "步"
                            && onset >= 0.38
                            && i == start + 2
                            && tokens[start] == "第"
                            && tokens[start + 1]
                                .chars()
                                .all(|c| "一二三四五六七八九十0123456789".contains(c))
                            && words.len() >= i + 4
                            && !protected[i]
                        {
                            score -= 5.0;
                        }
                        if right == "一" && phrases[i] < 0.0 && onset >= 0.28 {
                            score -= 1.8;
                        }
                        score -= (onset - 0.3).clamp(0.0, 0.2) * 12.0;
                    }
                    if i == start
                        && token.len() > 3
                        && token.chars().all(|ch| ch.is_ascii_alphabetic())
                        && right.chars().any(|c| ('一'..='鿿').contains(&c))
                    {
                        mandatory = true;
                    }
                }
            }
            if score < cost[start] {
                cost[start] = score;
                end[start] = i + 1;
            }
            if mandatory {
                break;
            }
        }
    }
    let mut cuts = BTreeSet::new();
    let mut i = 0;
    while i < words.len() {
        i = end[i].max(i + 1);
        cuts.insert(i);
    }
    cuts
}

pub(super) fn lay(
    lines: &[Line],
    pauses: &[(Tick, Tick)],
    hints: &[Hint],
    simplify: bool,
) -> Vec<Row> {
    // Native paragraphs may end in mid-sentence at the word limit.
    // A continuous clip can carry a caption across that boundary.
    let mut rows = Vec::new();
    let mut lines = lines.iter().peekable();
    while let Some(line) = lines.next() {
        let mut run = std::borrow::Cow::Borrowed(line.words.as_slice());
        while let Some(next) = lines.peek() {
            let Some((last, first)) = run.last().zip(next.words.first()) else {
                break;
            };
            if last.spot.clip != first.spot.clip
                || first.from < last.from
                || doc_view::secs(first.from) - doc_view::secs(last.to) >= 0.4
                || last.text.ends_with(['。', '！', '？', '!', '?', '.'])
            {
                break;
            }
            run.to_mut().extend_from_slice(&next.words);
            lines.next();
        }
        let words = run.as_ref();
        let anchors = boundaries(words, hints);
        let chinese = anchors.is_empty()
            && words
                .iter()
                .any(|w| w.text.chars().any(|c| ('一'..='鿿').contains(&c)));
        let cuts = chinese.then(|| chinese_breaks(words, pauses));
        let mut begin = 0;
        let mut chars = 0;
        for (i, word) in words.iter().enumerate() {
            chars += word.text.chars().count();
            let next = words.get(i + 1);
            let duration = doc_view::secs(word.to) - doc_view::secs(words[begin].from);
            let cjk = word.text.chars().any(|c| ('一'..='鿿').contains(&c));
            let split = next.is_none_or(|n| {
                if let Some(cuts) = &cuts {
                    return cuts.contains(&(i + 1));
                }
                let gap = doc_view::secs(n.from) - doc_view::secs(word.to);
                let limit = if cjk { 15 } else { 42 };
                let greeting = i == begin
                    && word.text.len() > 3
                    && word.text.chars().all(|c| c.is_ascii_alphabetic())
                    && n.text.chars().any(|c| ('一'..='鿿').contains(&c));
                let after = pauses.partition_point(|&(start, _)| start < word.from);
                let pause = pauses.get(after).is_some_and(|&(_, end)| end <= n.from);
                pause
                    || anchors.contains_key(&(i + 1))
                    || gap >= 0.4
                    || word
                        .text
                        .ends_with(['。', '！', '？', '!', '?', '.', '；', ';'])
                    || duration >= 3.2
                    || chars + n.text.chars().count() > limit
                    || (!anchors.contains_key(&begin)
                        && (greeting
                            || (gap >= 0.28 && chars >= 3)
                            || (chars >= 6
                                && (gap > 0.16 || word.text.ends_with([',', '，', '：'])))))
            });
            if split {
                let pieces = words[begin..=i]
                    .iter()
                    .cloned()
                    .enumerate()
                    .map(|(offset, mut w)| {
                        if simplify {
                            w.text = simplify_chinese(&w.text);
                            // A row already separates the clauses. Keep expressive punctuation
                            // and all source timings, including a standalone punctuation token.
                            if begin + offset == i
                                && w.text.chars().any(|c| ('一'..='鿿').contains(&c))
                            {
                                w.text.truncate(w.text.trim_end_matches(['，', '。']).len());
                            }
                        }
                        Piece::Said(w)
                    })
                    .collect();
                let at = anchors.get(&begin).copied().unwrap_or(words[begin].from);
                rows.push(Row {
                    at,
                    pieces,
                    marks: BTreeSet::new(),
                });
                begin = i + 1;
                chars = 0;
            }
        }
    }
    for &span in pauses {
        rows.push(Row {
            at: span.0,
            pieces: vec![Piece::Pause(span)],
            marks: BTreeSet::new(),
        });
    }
    rows.sort_by_key(|r| r.at);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_layers_before_joining_short_tails() {
        let cue = |start, end, text: &str| Hint {
            start: doc_view::tick(start),
            end: doc_view::tick(end),
            text: text.into(),
        };
        let hints = group(vec![
            cue(0.0, 0.5, "welcome"),
            cue(0.5, 1.1, "你好"),
            cue(1.4, 2.4, "一起来看"),
            cue(1.8, 2.4, "这个"),
            cue(2.4, 2.9, "例子"),
        ]);
        assert_eq!(hints.len(), 3);
        assert_eq!(hints[2].text, "一起来看这个例子");
    }
}
