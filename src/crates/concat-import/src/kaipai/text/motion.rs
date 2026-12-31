// SPDX-License-Identifier: AGPL-3.0-or-later

//! Translate supported animation references into editable native curves.
//! Never load or execute a vendor shader or script.
use super::*;
use concat_doc::model::{Animated, Ease, Key, Picture, WordLooks, WordMotion, WordMotionKind};

fn key(
    budget: &mut Budget,
    channel: &mut Animated<f64>,
    time: i64,
    value: f64,
) -> Result<(), String> {
    let at = Tick::new(ms(time)?);
    if channel.keys.last().is_some_and(|k| k.at >= at) {
        return Ok(());
    }
    budget.keys(1)?;
    channel.keys.push(Key {
        at,
        value,
        ease: Ease::Bezier {
            x1: 0.22,
            y1: 0.65,
            x2: 0.35,
            y2: 1.0,
        },
    });
    Ok(())
}

fn enter(
    budget: &mut Budget,
    channel: &mut Animated<f64>,
    duration: i64,
    from: f64,
) -> Result<(), String> {
    key(budget, channel, 0, from)?;
    key(budget, channel, duration, channel.value)
}

fn stage<'a>(b: &'a Value, p: &'a Value, name: &str) -> Option<(&'a Value, i64)> {
    [p, b].into_iter().find_map(|v| {
        let a = &v["animation"][name];
        let id = int(material(a))?;
        (id > 0).then_some((a, id))
    })
}

fn animated_words(title: &mut Title, kind: WordMotionKind, duration: i64, hide: bool) {
    // A short final syllable still needs a fully visible frame.
    let shortest = title
        .words
        .iter()
        .map(|w| w.end - w.start)
        .filter(|d| *d > 0.)
        .fold(0.25, f64::min);
    let looks = title.word_looks.get_or_insert_with(Default::default);
    if hide {
        looks.upcoming.opacity = Some(0.)
    }
    looks.motion = Some(WordMotion {
        kind,
        seconds: (duration as f64 / 1000.).min(shortest * 0.5),
    });
}

/// KaiPai's STM typewriter package advances by glyphs while the saved ASR
/// timing remains word-based. Concat's word painter can express the same
/// cadence when each glyph is represented as a short timed word. Keep the
/// original interval and split only its character span, so karaoke timing and
/// the source sentence remain unchanged.
fn split_glyph_words(title: &mut Title, vertical: bool, budget: &mut Budget) -> bool {
    let stride = if vertical { 2 } else { 1 };
    let glyphs = |w: &TimedWord| w.to.saturating_sub(w.from).div_ceil(stride);
    let count = title
        .words
        .iter()
        .map(|w| glyphs(w) as usize)
        .sum::<usize>();
    let Some(left) = budget.typewriter_glyphs.checked_sub(count) else {
        return false;
    };
    budget.typewriter_glyphs = left;
    let mut split = Vec::with_capacity(count);
    for word in &title.words {
        let count = glyphs(word);
        let span = word.end - word.start;
        for index in 0..count {
            let from = word.from + index * stride;
            let to = from + 1;
            let a = index as f64 / count as f64;
            let b = (index + 1) as f64 / count as f64;
            split.push(TimedWord {
                start: word.start + span * a,
                end: word.start + span * b,
                from,
                to,
                keyword: word.keyword,
            });
        }
    }
    title.words = split;
    true
}

/// Preserve actual speech times. In the absence of word times we use a
/// whole-title transition rather than inventing alignment.
pub(super) fn apply(
    b: &Value,
    p: &Value,
    title: &mut Title,
    pic: &mut Picture,
    len: i64,
    audit: &mut Audit,
) -> Result<Value, String> {
    let mut stages = Vec::new();
    let mut opening = 0;
    if let Some((a, id)) = stage(b, p, "openingAnimation") {
        audit.budget.report()?;
        let capability = audit.capability(id as u64);
        let d = int(&a["duration"]).unwrap_or(0).min(len);
        if a["clipEnabled"] == false || a["isEnabled"] == false {
            stages.push(json!({"stage":"in","id":id,"status":"disabled","capability":capability}));
        } else if d > 0 {
            opening = d;
            let effect = match capability["handler"].as_str() {
                Some("concat.text.motion.rise" | "concat.text.motion.rise-scale") => {
                    let start = pic.offset_y.value + 0.046;
                    enter(&mut audit.budget, &mut pic.offset_y, d, start)?;
                    enter(&mut audit.budget, &mut pic.opacity, d, 0.)?;
                    if id == 610045832 {
                        enter(&mut audit.budget, &mut pic.scale, d, 0.8)?;
                    }
                    "rise-approx"
                }
                Some("concat.text.motion.scale") => {
                    let s = if id == 610000004 { 1.65 } else { 0.72 };
                    enter(&mut audit.budget, &mut pic.scale, d, s)?;
                    enter(&mut audit.budget, &mut pic.opacity, d, 0.)?;
                    "zoom"
                }
                Some("concat.text.motion.shake") => {
                    let y = pic.offset_y.value;
                    for (at, v) in [
                        (0, 0.009),
                        (d / 4, -0.008),
                        (d / 2, 0.004),
                        (3 * d / 4, -0.002),
                        (d, 0.),
                    ] {
                        key(&mut audit.budget, &mut pic.offset_y, at, y + v)?;
                    }
                    "shake"
                }
                Some("concat.text.motion.slide-left") => {
                    let x = pic.offset_x.value;
                    enter(&mut audit.budget, &mut pic.offset_x, d, x + 0.052)?;
                    enter(&mut audit.budget, &mut pic.opacity, d, 0.)?;
                    "slide-left"
                }
                Some("concat.text.motion.pop") => {
                    key(&mut audit.budget, &mut pic.scale, 0, 0.52)?;
                    key(&mut audit.budget, &mut pic.scale, d * 2 / 3, 1.09)?;
                    key(&mut audit.budget, &mut pic.scale, d, 1.)?;
                    enter(&mut audit.budget, &mut pic.opacity, (d / 3).max(1), 0.)?;
                    "pop"
                }
                Some("concat.text.motion.fold") => {
                    enter(&mut audit.budget, &mut pic.scale, d, 0.66)?;
                    enter(&mut audit.budget, &mut pic.opacity, d, 0.)?;
                    "fold-approx"
                }
                Some("concat.text.motion.spoken-words" | "concat.text.motion.particle")
                    if !title.words.is_empty() =>
                {
                    let kind = match id {
                        610000022 => WordMotionKind::Rise,
                        610017353 => WordMotionKind::Pop,
                        _ => WordMotionKind::Fade,
                    };
                    // KaiPai's typewriter and particle STM packages reveal a
                    // word in place, then settle the whole line. A short
                    // picture fade keeps the first glyph from popping in one
                    // frame while retaining the speech clock as the source of
                    // truth for the following words.
                    if id == 610000010 || id == 610059016 {
                        let settle = d.min(220).max(1);
                        enter(&mut audit.budget, &mut pic.opacity, settle, 0.)?;
                    }
                    let typewriter = id == 610000010
                        && split_glyph_words(title, p["isVertical"] == true, &mut audit.budget);
                    animated_words(title, kind, d, id != 610017353);
                    if id == 610059016 {
                        key(&mut audit.budget, &mut pic.scale, 0, 0.985)?;
                        key(&mut audit.budget, &mut pic.scale, d.min(260), 1.0)?;
                        "particle-spoken-words"
                    } else if typewriter {
                        "typewriter-spoken-words"
                    } else {
                        "spoken-words"
                    }
                }
                Some("concat.text.motion.spoken-words" | "concat.text.motion.particle") => {
                    enter(&mut audit.budget, &mut pic.opacity, d, 0.)?;
                    "fade"
                }
                Some("concat.text.motion.fade") if id != 610112496 => {
                    enter(&mut audit.budget, &mut pic.opacity, d, 0.)?;
                    "fade"
                }
                _ => {
                    opening = 0;
                    audit.warn("Unmapped caption opening animation");
                    "unsupported"
                }
            };
            if effect != "unsupported"
                && a["isActiveWordColor"] == true
                && !title.words.is_empty()
                && let Some(c) = color(&a["activeWordColor"])
            {
                title
                    .word_looks
                    .get_or_insert_with(|| Box::new(WordLooks::default()))
                    .spoken
                    .color = Some(c);
            }
            let reason = if effect == "unsupported" {
                Some("unsupported-opening")
            } else if effect == "fade" && !matches!(id, 610000003 | 610000024) {
                Some("missing-word-timing")
            } else if id == 610000010 && effect == "spoken-words" {
                audit.warn("Typewriter glyph budget reached; kept whole word timings");
                Some("glyph-budget")
            } else {
                None
            };
            stages.push(json!({"stage":"in","id":id,"durationMs":d,"effect":effect,
                "status":if effect=="unsupported" {"skipped"} else {"applied"},"reason":reason,"capability":capability}));
        } else {
            stages.push(json!({"stage":"in","id":id,"status":"skipped","reason":"invalid-duration","capability":capability}));
            audit.warn("Non-positive animation duration ignored");
        }
    }
    if let Some((a, id)) = stage(b, p, "endingAnimation") {
        let d = int(&a["duration"]).unwrap_or(0).min(len - opening);
        audit.budget.report()?;
        let capability = audit.capability(id as u64);
        if a["clipEnabled"] == false || a["isEnabled"] == false {
            stages.push(json!({"stage":"out","id":id,"status":"disabled","capability":capability}));
        } else if d > 0 && capability["handler"] == "concat.text.motion.fade" {
            let opacity = pic.opacity.value;
            key(&mut audit.budget, &mut pic.opacity, len - d, opacity)?;
            key(&mut audit.budget, &mut pic.opacity, len, 0.)?;
            stages.push(json!({"stage":"out","id":id,"status":"applied","durationMs":d,"effect":"fade","capability":capability}));
        } else {
            stages.push(json!({"stage":"out","id":id,"status":"skipped","reason":if d<=0 {"no-time"} else {"unsupported-ending"},"capability":capability}));
            audit.warn("Unmapped or overlapping caption ending animation");
        }
    }
    for name in ["loopingAnimation", "groupAnimation"] {
        if let Some((a, id)) = stage(b, p, name) {
            audit.budget.report()?;
            let disabled = a["clipEnabled"] == false || a["isEnabled"] == false;
            stages.push(json!({"stage":name,"id":id,"status":if disabled {"disabled"} else {"skipped"},"reason":"unsupported-stage","capability":audit.capability(id as u64)}));
            if !disabled {
                audit.warn("Group or looping text motion not rendered");
            }
        }
    }
    Ok(Value::Array(stages))
}
