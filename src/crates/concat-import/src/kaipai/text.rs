// SPDX-License-Identifier: AGPL-3.0-or-later

//! Speech and display spans are independent. Never trim one title to
//! the next title's onset: two or three phrases may be visible together.
use super::*;
use concat_doc::model::{Color, TimedWord, Title};

fn color(v: &Value) -> Option<Color> {
    let hex = v.as_str()?.strip_prefix('#')?;
    if !matches!(hex.len(), 6 | 8) || !hex.is_ascii() {
        return None;
    }
    let channel = |i| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some(Color {
        r: channel(0)?,
        g: channel(2)?,
        b: channel(4)?,
        a: if hex.len() == 8 { channel(6)? } else { 255 },
    })
}

fn pieces(v: &Value) -> Result<&[Value], String> {
    list(&v["bubbleFormula"], "textPieceFormulas")
}
fn visible(v: &Value) -> bool {
    v["clipEnabled"] != false && v["isBubbleShow"] != false
}
fn words(sentence: &Value, text: &str, start: i64, end: i64) -> Option<Vec<TimedWord>> {
    let mut words = Vec::new();
    let mut full = String::new();
    let mut offset = 0;
    for unit in sentence["showWordList"].as_array()? {
        let s = unit["word"].as_str()?;
        full.push_str(s);
        let from = offset;
        offset += u32::try_from(s.chars().count()).ok()?;
        if s.trim().is_empty() {
            continue;
        }
        let a = int(&unit["showStartTime"])?;
        let b = int(&unit["showEndTime"])?;
        if a < start || a > b || b > end {
            return None;
        }
        words.push(TimedWord {
            start: (a - start) as f64 / 1000.,
            end: (b - start) as f64 / 1000.,
            from,
            to: offset,
            keyword: false,
        });
    }
    (full == text).then_some(words)
}

pub(super) fn read(
    t: &Value,
    frame: &Frame,
    out: &mut Vec<Placement>,
    audit: &mut Audit,
) -> Result<(), String> {
    let all = list(t, "bubbles")?;
    let mut children = BTreeSet::new();
    let mut covered = BTreeSet::new();
    for b in all {
        if int(&b["type"]) == Some(9)
            && visible(b)
            && pieces(b)?.iter().any(|p| {
                p["isVisible"] != false && p["text"].as_str().is_some_and(|s| !s.trim().is_empty())
            })
        {
            if let Some(id) = b["itemId"].as_str() {
                children.insert(id);
            }
            covered.extend(list(b, "bubbleMapIDs")?.iter().filter_map(Value::as_str));
        }
    }
    for b in all {
        let kind = int(&b["type"]).unwrap_or_default();
        let caption = matches!(kind, 4 | 9);
        let role = match kind {
            4 => "sentence",
            9 => "caption",
            2 => "sticker",
            1 => "emphasis",
            5 => "label",
            12 => "card",
            _ => "title",
        };
        if !visible(b) {
            audit.record(b, role, "disabled");
            continue;
        }
        if kind == 4
            && (b["itemId"].as_str().is_some_and(|id| covered.contains(id))
                || list(b, "bubbleMapIDs")?
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|id| children.contains(id)))
        {
            audit.record(b, role, "parent-only");
            continue;
        }
        let parts: Vec<_> = pieces(b)?
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                p["isVisible"] != false && p["text"].as_str().is_some_and(|s| !s.trim().is_empty())
            })
            .collect();
        if parts.is_empty() {
            audit.record(b, role, "not-rendered");
            audit.warn("Stickers or textless bubbles are not rendered");
            continue;
        }
        let (start, end) = span(b)?;
        let z = &b["bubbleFormula"];
        let rec = audit.record(b, role, "editable-static");
        audit.records[rec]["material"] = b["materialID"].clone();
        audit.records[rec]["formula"] = b["subtitleFormula"]["formulaID"].clone();
        if b["isBehindHuman"] == true {
            audit.warn("Behind-person text is placed in front");
        }
        audit.warn("Text styles are approximate. Animation is not rendered.");
        let zoom = num(&z["zoomScale"], 1.).clamp(0.1, 5.);
        let aspect = frame.width.get() as f64 / frame.height.get() as f64;
        // P1 fallback when the external art-font package has no native metrics.
        let size =
            ((if caption { 0.073 } else { 0.082 }) * zoom * aspect.min(1.)).clamp(0.015, 0.2);
        for (row, (idx, p)) in parts.iter().enumerate() {
            if out.len() >= 100_000 {
                return Err("Too many KaiPai pieces".into());
            }
            let text = p["text"].as_str().unwrap_or_default();
            let sf = &b["subtitleFormula"];
            let sentence = if sf["splitSentence"].is_object() {
                &sf["splitSentence"]
            } else {
                &sf["subtitleASRs"][*idx]["sentence"]
            };
            let timed = words(sentence, text, start, end);
            if timed.is_none() && kind == 9 {
                audit.warn("Some words lack matching timing. Kept static text.");
            }
            let font = p["fontName"].as_str().unwrap_or_default();
            let serif = font.contains("Song") || font.contains("Serif") || font.contains("FZQK");
            let mut look = Look::default();
            let x = num(&z["relativeCenterX"], 0.5);
            let y = num(&z["relativeCenterY"], 0.5);
            let shift = (row as f64 - (parts.len() - 1) as f64 / 2.) * size * 1.48;
            look.picture.offset_x.value = x - 0.5;
            look.picture.offset_y.value = y - 0.5 + shift;
            look.picture.opacity.value = num(&z["alpha"], 1.).clamp(0., 1.);
            let max_chars = text
                .lines()
                .map(|line| line.chars().count())
                .max()
                .unwrap_or(1)
                .max(1);
            let fit = 1.88 * x.min(1. - x).max(0.12) * aspect / (max_chars as f64 * 1.38);
            let title = Title {
                content: text.to_owned(),
                words: timed.unwrap_or_default(),
                font_family: if serif && !caption {
                    "SimSun"
                } else {
                    "Microsoft YaHei"
                }
                .into(),
                font_size: size.min(fit.max(0.012)),
                color: color(&p["textColor"])
                    .or_else(|| color(&p["textOriginColor"]))
                    .unwrap_or(Color::WHITE),
                opacity: num(&p["textAlpha"], 1.).clamp(0., 1.),
                stroke_width: if p["showStroke"] == true {
                    0.003
                } else {
                    0.002
                },
                shadow: true,
                ..Title::default()
            };
            out.push(Placement {
                record: rec,
                group: if caption { 2 } else { 3 },
                layer: int(&b["layerIndex"]).unwrap_or(0),
                start,
                end,
                content: Content::Title(title),
                look,
            });
        }
    }
    Ok(())
}
