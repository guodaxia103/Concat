// SPDX-License-Identifier: AGPL-3.0-or-later
//! Geometry is evaluated in the saved canvas. A fixed side constrains width,
//! not the anchor, and zoom must not be applied again in Picture::scale.
use super::*;
use concat_doc::model::TextRun;

pub(super) fn style(
    b: &Value,
    p: &Value,
    row: usize,
    rows: usize,
    frame: &Frame,
    title: &mut Title,
    look: &mut Look,
) {
    let z = &b["bubbleFormula"];
    let aspect = frame.width.get() as f64 / frame.height.get() as f64;
    let zoom = num(&z["zoomScale"], 1.).clamp(0.1, 5.);
    let x = num(&z["relativeCenterX"], 0.5);
    let y = num(&z["relativeCenterY"], 0.5);
    let mat = int(&b["materialID"]).unwrap_or_default();
    let caption = matches!(int(&b["type"]), Some(4 | 9));
    let factor = zoom * aspect.min(1.);
    // Package-specific cap-height estimates, measured at the original
    // landscape composition. Other layouts retain the saved block centre.
    let (height, dy) = match (mat, row, rows) {
        (605176156, 0, 2) => (0.136, -0.117 * factor),
        (605176156, 1, 2) => (0.077, -0.001 * factor),
        (605000997 | 605000998, _, 1) => (0.116, 0.),
        (605095077, _, 1) => (0.108, 0.),
        (605033451, _, 1) => (0.109, 0.),
        _ => {
            let h = if caption { 0.075 } else { 0.082 };
            (h, (row as f64 - (rows - 1) as f64 / 2.) * h * factor * 1.35)
        }
    };
    let anchor = y + dy;
    look.picture.offset_x.value = x - 0.5;
    look.picture.offset_y.value = anchor - 0.5;
    look.picture.opacity.value = num(&z["alpha"], 1.).clamp(0., 1.);
    let edge = num(&b["fixedPosition"], -1.);
    let radius = match int(&b["fixedPositionType"]) {
        Some(1) if edge > 0. && edge < x => x - edge,
        Some(2) if edge < 1. && edge > x => edge - x,
        _ => 1.,
    };
    let tracking = (num(&p["textWordSpacing"], 0.) / 1000.).clamp(-0.15, 0.3);
    let units = title
        .content
        .lines()
        .map(|line| {
            line.chars()
                .map(|c| {
                    if c.is_ascii_whitespace() {
                        0.32
                    } else if c.is_ascii() {
                        0.65
                    } else {
                        1.
                    }
                })
                .sum::<f64>()
                + tracking * line.chars().count().saturating_sub(1) as f64
        })
        .fold(1., f64::max);
    let fit = 2. * aspect * (x.min(1. - x) - 0.012).max(0.08).min(radius) / units;
    let size = (height * factor).min(fit).clamp(0.012, 0.22);
    title.font_size = size;
    title.tracking = tracking * size;
    title.color = color(&p["textColor"])
        .or_else(|| color(&p["textOriginColor"]))
        .unwrap_or(Color::WHITE);
    title.opacity = num(&p["textAlpha"], 1.).clamp(0., 1.);
    title.italic = p["isItalic"] == true;
    title.underline = p["isUnderLine"] == true;
    title.strikethrough = p["isStrikeThrough"] == true;
    title.font_weight = if p["isBold"] == true { 900. } else { 700. };
    // Behind-subject labels lose their original contrast layer in P2.
    title.shadow = p["showShadow"] == true || p["showGlow"] == true || b["isBehindHuman"] == true;
    title.stroke_color = color(&p["strokeColor"]).unwrap_or(Color::BLACK);
    title.stroke_width = if p["showStroke"] == true {
        (num(&p["strokeWidth"], 1.) * 0.0025).clamp(0.001, 0.012)
    } else if title.shadow {
        0.0025
    } else {
        0.
    };
    if p["showTextColorBackground"] == true {
        title.plate = color(&p["textBackgroundColor"]);
        title.plate_padding_x = size * 0.18;
        title.plate_padding_y = size * 0.09;
    }
}

pub(super) fn highlights(p: &Value, title: &mut Title, audit: &mut Audit) -> Result<(), String> {
    let chars = title.content.chars().count();
    for mark in list(p, "highlightTexts")? {
        let text = mark
            .as_str()
            .or_else(|| mark["text"].as_str())
            .unwrap_or("");
        let range = if let (Some(start), Some(length)) = (int(&mark["start"]), int(&mark["length"]))
        {
            start.checked_add(length).map(|end| (start, end))
        } else if !text.is_empty() {
            title.content.find(text).map(|i| {
                let start = title.content[..i].chars().count() as i64;
                (start, start + text.chars().count() as i64)
            })
        } else {
            None
        };
        let Some((start, end)) = range.filter(|&(a, b)| a >= 0 && b > a && b <= chars as i64)
        else {
            audit.warn("Unmatched keyword highlight");
            continue;
        };
        let (start, end) = (start as u32, end as u32);
        if title.runs.iter().any(|r| r.start < end && start < r.end) {
            audit.warn("Overlapping highlight skipped");
            continue;
        }
        let fill = color(&mark["textColor"])
            .or_else(|| color(&mark["color"]))
            .unwrap_or(Color {
                r: 255,
                g: 214,
                b: 92,
                a: 255,
            });
        title.runs.push(TextRun {
            start,
            end,
            color: Some(fill),
            font_weight: Some(800.),
            ..Default::default()
        });
        for w in &mut title.words {
            w.keyword |= start < w.to && w.from < end;
        }
    }
    title.runs.sort_by_key(|r| r.start);
    Ok(())
}
