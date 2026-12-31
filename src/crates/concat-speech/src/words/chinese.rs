// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Concat contributors

//! Dictionary boundaries for character-timed Chinese. Keep the small units for
//! selection and animation even where the layout must not split a compound.
use concat_doc::model::word_spans;

/// Use Chinese grammar only for a Chinese run. In auto mode, kana and
/// Hangul outweigh Han characters shared with those writing systems.
pub fn applies(language: Option<&str>, chars: impl Iterator<Item = char>) -> bool {
    if !matches!(language, None | Some("" | "auto")) {
        return matches!(language, Some("zh" | "yue"));
    }
    let mut han = false;
    for c in chars {
        match c {
            '一'..='鿿' => han = true,
            'ぁ'..='ヿ' | 'ｦ'..='ﾟ' | '가'..='힣' | 'ㄱ'..='ㆎ' | 'ᄀ'..='ᇿ' => {
                return false;
            }
            _ => {}
        }
    }
    han
}

/// Does this token consist of a hesitation sound?
pub fn hesitation(text: &str) -> bool {
    matches!(
        text.trim_matches(|c: char| !c.is_alphanumeric()),
        "嗯" | "呃" | "唔"
    )
}

/// A true entry marks a bad place for a line break after the corresponding token.
pub fn protected<'a>(tokens: impl Iterator<Item = &'a str>) -> Vec<bool> {
    word_boundaries(tokens, true)
}

/// Protect ICU word interiors and optionally Chinese grammatical units.
pub fn word_boundaries<'a>(tokens: impl Iterator<Item = &'a str>, chinese: bool) -> Vec<bool> {
    let parts: Vec<_> = tokens.collect();
    let mut protected = vec![false; parts.len()];
    if !parts
        .iter()
        .any(|p| p.starts_with(|c| ('一'..='鿿').contains(&c)))
    {
        return protected;
    }
    let text = parts.concat();
    let spans = word_spans(&text);
    let mut pos = 0;
    let mut byte = 0;
    for (i, pair) in parts.windows(2).enumerate() {
        let (left, right) = (pair[0], pair[1]);
        byte += left.len();
        pos += left.chars().count() as u32;
        let at = spans.partition_point(|s| s.2 <= pos);
        protected[i] = spans.get(at).is_some_and(|s| s.1 < pos && pos < s.2);
        if !chinese {
            continue;
        }
        // CTC emits a character at a time, sometimes with trailing punctuation.
        // Keep a quantity with its unit, including Arabic numerals.
        if left.ends_with([
            '一', '二', '两', '三', '四', '五', '六', '七', '八', '九', '十',
        ]) || left.ends_with(|c: char| c.is_ascii_digit())
        {
            protected[i] |= right.starts_with([
                '个', '条', '步', '次', '种', '点', '段', '分', '秒', '天', '年', '月', '页', '件',
                '元', '%', '％',
            ]);
        }
        let tail = &text[byte..];
        protected[i] |= left.ends_with('第')
            || ["一下", "中的", "里的", "上的", "的话"]
                .iter()
                .any(|s| tail.starts_with(s))
            || (left.ends_with('一') && right.starts_with('下'))
            || right.starts_with(['的', '了', '吗', '吧', '呢', '呀', '着', '过']);
    }
    protected
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protects_compounds_without_merging_character_times() {
        let cuts = protected(["公", "园", "里", "两", "条"].into_iter());
        assert!(cuts[0] && cuts[3]);
    }

    #[test]
    fn keeps_character_timed_suffixes_and_quantities_attached() {
        let cuts =
            protected(["看", "一", "下", "两", "步，", "5", "分", "钟", "里", "的"].into_iter());
        for i in [0, 1, 3, 5, 7, 8] {
            assert!(cuts[i], "unexpected boundary at {i}");
        }
        assert!(!cuts[4]);
        assert!(protected(["两", "步。"].into_iter())[0]);
        assert!(protected(["15", "分钟"].into_iter())[0]);
    }
}
