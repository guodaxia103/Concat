// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Concat contributors

//! Candidate false starts only. Never remove the final take, or treat a
//! doubled character ("看看", "等等") as a repeated sentence.
use crate::words::Said;
use concat_speech::words::chinese::hesitation;

pub(super) fn enabled(language: Option<&str>, plain: &[String]) -> bool {
    matches!(language, Some("zh" | "yue"))
        || (matches!(language, None | Some("" | "auto")) && plain.iter().any(|s| han(s)))
}
pub(super) fn han(s: &str) -> bool {
    s.chars().any(|c| matches!(c, '一'..='鿿'))
}

pub(super) fn filler(said: &Said, plain: &[String], i: usize) -> bool {
    // A faint second speaker can decode as a string of uncertain hesitation
    // sounds under noise. Keep these words in the transcript and out of the
    // default deletion, even when VAD also missed the speaker.
    let word = &said.words[i];
    if (!said.exact && word.confidence < 0.65) || !hesitation(&plain[i]) {
        return false;
    }
    // A Cantonese negation remains meaningful even in mixed-language audio.
    // Never infer permission to cut it from the next token's spelling.
    if plain[i] == "唔" || (plain[i] == "呃" && plain.get(i + 1).is_some_and(|s| s == "逆")) {
        return false;
    }
    // A standalone reply can be an entire turn. Require a preceding utterance
    // in the same phrase and no terminal punctuation on the sound itself.
    let ends = |s: &str| {
        s.trim_end()
            .ends_with(['。', '！', '？', '；', '!', '?', '.'])
    };
    i > 0
        && !ends(&word.text)
        && !ends(&said.words[i - 1].text)
        && word.start - said.words[i - 1].end <= super::AT_ONCE
}

/// Compare the original adjacent token ranges, skipping only trailing
/// hesitation sounds. Never bridge an intervening, unrelated sentence.
pub(super) fn restart(
    said: &Said,
    plain: &[String],
    spoken: &[usize],
    at: usize,
    len: usize,
) -> bool {
    let Some(both) = spoken.get(at..at + 2 * len) else {
        return false;
    };
    let (a, b) = both.split_at(len);
    let words = &said.words;
    let last = a[len - 1];
    let gap = words[b[0]].start - words[last].end;
    let hesitated = b[0] > last + 1;
    if a[0] + len - 1 != last
        || b[0] + len - 1 != b[len - 1]
        || gap > 2.4
        || (!hesitated && (gap > 0.85 || gap < 0.0))
        || words[last]
            .text
            .ends_with(['。', '！', '？', '；', '!', '?', '.'])
        || !a
            .iter()
            .zip(b)
            .all(|(&x, &y)| !plain[x].is_empty() && plain[x] == plain[y])
        || !a.iter().any(|&i| han(&plain[i]))
    {
        return false;
    }
    let chars: usize = a.iter().map(|&i| plain[i].chars().count()).sum();
    if chars < 2 || (!hesitated && chars < 4 && gap < 0.18) {
        return false;
    }
    if !hesitated && words[last].text.ends_with(['，', ',', '、', '：']) {
        return false;
    }
    // CTC punctuation can disappear under music. A standalone phrase
    // after a sentence break, followed by a new take that expands it,
    // may be deliberate emphasis. Require stronger evidence than the
    // repeated prefix alone before selecting the whole phrase for removal.
    if !said.exact
        && !hesitated
        && gap >= 0.09
        && words[last].end - words[a[0]].start >= 1.0
        && let Some(prev) = a[0].checked_sub(1).map(|i| &words[i])
        && prev.text.ends_with(['。', '！', '？', '!', '?', '.'])
        && words[a[0]].start - prev.end >= 0.24 - 1e-6
    {
        return false;
    }
    [a, b].iter().all(|part| {
        part.windows(2).all(|p| {
            let left = &words[p[0]];
            !left.text.ends_with(['。', '！', '？', '；', '!', '?', '.'])
                && words[p[1]].start - left.end < 0.65
        })
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Kind, find, tests::said};
    #[test]
    fn keeps_uncertain_ctc_interjections_out_of_bulk_deletion() {
        let (mut s, sound) = said("视 频。 嗯 嗯 第 一 步");
        s.exact = false;
        s.words[2].confidence = 0.50;
        s.words[3].confidence = 0.52;
        assert!(find(&s, &sound, Some("zh")).is_empty());
        s.words[3].confidence = 0.92;
        let found = find(&s, &sound, Some("zh"));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].words, 3..4);
    }

    #[test]
    fn negation_and_standalone_replies_survive_tokenization() {
        for language in [Some("yue"), Some("zh"), None] {
            for text in [
                "我 唔 要",
                "我 唔可以",
                "我 唔 識",
                "唔 系",
                "嗯。",
                "是 吗？ 嗯",
                "嗯 好",
            ] {
                let (s, sound) = said(text);
                assert!(find(&s, &sound, language).is_empty(), "{text}");
            }
        }
        let (mut s, mut sound) = said("好 嗯");
        s.words[1].start += 1.;
        s.words[1].end += 1.;
        // Move the VAD span too, or the fixture describes extra, untranscribed speech.
        sound.speech = s.words.iter().map(|w| (w.start, w.end)).collect();
        assert!(find(&s, &sound, None).is_empty());
    }

    #[test]
    fn keeps_final_attempt_and_separates_hesitations() {
        let (mut s, sound) = said("今 天 嗯 今 天 嗯 今 天 带 大 家");
        s.exact = false; // CTC ends are estimates, so there are no synthetic gap fillers.
        for (i, w) in s.words.iter_mut().enumerate() {
            let shift = (i / 3) as f64;
            w.start += shift;
            w.end += shift;
        }
        let f = find(&s, &sound, None);
        let ranges = |k| {
            f.iter()
                .filter(|x| x.kind == k)
                .map(|x| x.words.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(ranges(Kind::Hesitation), [2..3, 5..6]);
        assert_eq!(ranges(Kind::Repeat), [0..2, 3..5]);
    }
    #[test]
    fn keeps_a_separate_intro_but_still_finds_mid_sentence_restarts() {
        let (mut s, sound) = said("介 绍。 新 的 方 法 新 的 方 法 有 三 种");
        s.exact = false;
        for w in &mut s.words[2..] {
            w.start += 0.3;
            w.end += 0.3;
        }
        assert!(find(&s, &sound, None).is_empty());
        s.words[1].text = "绍".into();
        assert_eq!(find(&s, &sound, None)[0].words, 2..6);
    }

    #[test]
    fn preserves_doubled_characters_and_complete_sentences() {
        for text in [
            "好 好 学 习 等 等",
            "非 常 ， 非 常 好",
            "开 始。 开 始 录 制",
            "呃 逆",
            "对 对",
            "试 一 试",
        ] {
            let (s, sound) = said(text);
            assert!(find(&s, &sound, Some("zh")).is_empty(), "{text}");
        }
        let (s, sound) = said("今 天 我 们 今 天 我 们 开 始");
        assert_eq!(find(&s, &sound, Some("zh"))[0].words, 0..4);
    }
}
