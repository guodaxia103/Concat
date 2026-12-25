// SPDX-License-Identifier: AGPL-3.0-or-later

//! Translate supported animation references into editable native curves.
//! Never load or execute a vendor shader or script.
use super::*;
use concat_doc::model::{Animated, Ease, Key, Picture, WordLooks, WordMotion, WordMotionKind};

fn key(channel: &mut Animated<f64>, time: i64, value: f64) -> Result<(), String> {
    let at = Tick::new(ms(time)?);
    if channel.keys.last().is_some_and(|k| k.at >= at) {
        return Ok(());
    }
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

fn enter(channel: &mut Animated<f64>, duration: i64, from: f64) -> Result<(), String> {
    key(channel, 0, from)?;
    key(channel, duration, channel.value)
}

fn stage<'a>(b: &'a Value, p: &'a Value, name: &str) -> Option<(&'a Value, i64)> {
    [p, b].into_iter().find_map(|v| {
        let a = &v["animation"][name];
        let id = int(&a["materialId"])?;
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
        let d = int(&a["duration"]).unwrap_or(0).min(len);
        if d > 0 {
            opening = d;
            let effect = match id {
                610000016 | 610006519 | 610016503 | 610045832 => {
                    let start = pic.offset_y.value + 0.046;
                    enter(&mut pic.offset_y, d, start)?;
                    enter(&mut pic.opacity, d, 0.)?;
                    if id == 610045832 {
                        enter(&mut pic.scale, d, 0.8)?;
                    }
                    "rise-approx"
                }
                610000001 | 610000004 | 610090873 => {
                    let s = if id == 610000004 { 1.65 } else { 0.72 };
                    enter(&mut pic.scale, d, s)?;
                    enter(&mut pic.opacity, d, 0.)?;
                    "zoom"
                }
                610056465 | 610000017 | 610065522 => {
                    let y = pic.offset_y.value;
                    for (at, v) in [
                        (0, 0.009),
                        (d / 4, -0.008),
                        (d / 2, 0.004),
                        (3 * d / 4, -0.002),
                        (d, 0.),
                    ] {
                        key(&mut pic.offset_y, at, y + v)?;
                    }
                    "shake"
                }
                610076118 => {
                    let x = pic.offset_x.value;
                    enter(&mut pic.offset_x, d, x + 0.052)?;
                    enter(&mut pic.opacity, d, 0.)?;
                    "slide-left"
                }
                610064519 => {
                    key(&mut pic.scale, 0, 0.52)?;
                    key(&mut pic.scale, d * 2 / 3, 1.09)?;
                    key(&mut pic.scale, d, 1.)?;
                    enter(&mut pic.opacity, (d / 3).max(1), 0.)?;
                    "pop"
                }
                610053550 => {
                    enter(&mut pic.scale, d, 0.66)?;
                    enter(&mut pic.opacity, d, 0.)?;
                    "fold-approx"
                }
                610000022 | 610043523 | 610000010 | 610041387 | 610017353
                    if !title.words.is_empty() =>
                {
                    let kind = match id {
                        610000022 => WordMotionKind::Rise,
                        610017353 => WordMotionKind::Pop,
                        _ => WordMotionKind::Fade,
                    };
                    animated_words(title, kind, d, id != 610017353);
                    "spoken-words"
                }
                610000003 | 610000024 | 610000022 | 610043523 | 610000010 | 610041387
                | 610017353 => {
                    enter(&mut pic.opacity, d, 0.)?;
                    "fade"
                }
                _ => {
                    opening = 0;
                    audit.warn("Unmapped caption opening animation");
                    "unsupported"
                }
            };
            if a["isActiveWordColor"] == true
                && !title.words.is_empty()
                && let Some(c) = color(&a["activeWordColor"])
            {
                title
                    .word_looks
                    .get_or_insert_with(|| Box::new(WordLooks::default()))
                    .spoken
                    .color = Some(c);
            }
            if effect != "unsupported" {
                stages.push(json!({"stage":"in","id":id,"durationMs":d,"effect":effect}));
            }
        } else {
            audit.warn("Non-positive animation duration ignored");
        }
    }
    if let Some((a, id)) = stage(b, p, "endingAnimation") {
        let d = int(&a["duration"]).unwrap_or(0).min(len - opening);
        if d > 0 && matches!(id, 610112496 | 610000003 | 610000024) {
            let opacity = pic.opacity.value;
            key(&mut pic.opacity, len - d, opacity)?;
            key(&mut pic.opacity, len, 0.)?;
            stages.push(json!({"stage":"out","id":id,"durationMs":d,"effect":"fade"}));
        } else {
            audit.warn("Unmapped or overlapping caption ending animation");
        }
    }
    if stage(b, p, "loopingAnimation")
        .or_else(|| stage(b, p, "groupAnimation"))
        .is_some()
    {
        audit.warn("Group or looping text motion not rendered");
    }
    Ok(Value::Array(stages))
}
