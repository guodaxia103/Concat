// SPDX-License-Identifier: AGPL-3.0-or-later
//! Geometry is evaluated in the saved canvas. A fixed side constrains width,
//! not the anchor, and zoom must not be applied again in Picture::scale.
use super::*;
use concat_doc::model::TextRun;

pub(in crate::kaipai) fn width_units(content: &str, tracking: f64) -> f64 {
    content
        .lines()
        .map(|line| {
            line.chars()
                .map(|c| if c.is_ascii() { 0.65 } else { 1. })
                .sum::<f64>()
                + tracking * line.chars().count().saturating_sub(1) as f64
        })
        .fold(1., f64::max)
}

// Both native ranges use Unicode scalars. A prefix count lets us drop
// whitespace and insert line breaks without searching for repeated words.
pub(super) fn vertical(title: &mut Title) {
    let mut content = String::new();
    let mut prefix = vec![0u32];
    let mut count = 0;
    for c in title.content.chars() {
        if !c.is_whitespace() {
            if count > 0 {
                content.push('\n');
            }
            content.push(c);
            count += 1;
        }
        prefix.push(count);
    }
    let remap = |a: &mut u32, b: &mut u32| {
        let (first, last) = (prefix[*a as usize], prefix[*b as usize]);
        if first >= last {
            return false;
        }
        *a = 2 * first;
        *b = 2 * last - 1;
        true
    };
    title
        .runs
        .retain_mut(|run| remap(&mut run.start, &mut run.end));
    title.words.retain_mut(|w| remap(&mut w.from, &mut w.to));
    mark_keywords(title);
    title.content = content;
}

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
    let mat = int(material(b)).unwrap_or_default();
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
    } else if title.shadow && p["showStroke"].is_null() {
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

// The saved single-line position is authoritative. Use the package's relative
// line boxes only within a multi-line group; hidden pieces keep their indices.
pub(super) fn package(
    b: &Value,
    p: &Value,
    index: usize,
    frame: &Frame,
    lines: &[LineMetric],
    title: &mut Title,
    look: &mut Look,
) {
    let z = &b["bubbleFormula"];
    let aspect = frame.width.get() as f64 / frame.height.get() as f64;
    let zoom = num(&z["zoomScale"], 1.).clamp(0.1, 5.) * aspect.min(1.);
    let id = int(material(b)).unwrap_or(0);
    let vertical = p["isVertical"] == true;
    let ratio = if vertical { 0.00091 } else { 0.00081 };
    let mut size = title.font_size;
    if let Some(line) = lines.get(index) {
        if !matches!(
            id,
            605176156 | 605000997 | 605000998 | 605095077 | 605033451
        ) {
            size = (line.size * zoom * ratio).clamp(0.012, 0.22);
            if lines.len() > 1 {
                let anchor = |axis: usize| {
                    lines.iter().map(|l| l.center[axis]).sum::<f64>() / lines.len() as f64
                };
                let dx = (line.center[0] - anchor(0)) * ratio * zoom / aspect;
                let dy = (line.center[1] - anchor(1)) * ratio * zoom;
                look.picture.offset_x.value += (dx).clamp(-0.12, 0.12);
                look.picture.offset_y.value =
                    num(&z["relativeCenterY"], 0.5) - 0.5 + dy.clamp(-0.27, 0.27);
            }
        }
    }
    if vertical {
        let count = title.content.lines().count().max(1);
        size = size.min(0.37 / count as f64);
    }
    if vertical && id == 605103380 {
        size *= 0.84;
        look.picture.offset_y.value -= 0.065;
        title.plate = Some(if index == 0 {
            Color {
                r: 6,
                g: 169,
                b: 236,
                a: 225,
            }
        } else {
            Color {
                r: 255,
                g: 255,
                b: 255,
                a: 215,
            }
        });
        title.plate_padding_x = size * 0.12;
        title.plate_padding_y = size * 0.24;
    }
    if id == 605098554 && p["showTextColorBackground"] != true {
        title.plate = Some(Color {
            r: 0,
            g: 0,
            b: 0,
            a: 90,
        });
        title.plate_padding_x = size * 0.32;
        title.plate_padding_y = size * 0.25;
    }
    if id == 605188926 {
        size = if index == 0 { 0.079 } else { 0.067 } * zoom;
        look.picture.offset_y.value =
            num(&z["relativeCenterY"], 0.5) - 0.5 + if index == 0 { -0.065 } else { 0.025 } * zoom;
        look.picture.offset_x.value = num(&z["relativeCenterX"], 0.5) - 0.5
            + if index == 0 {
                0.
            } else {
                0.075 * zoom / aspect
            };
    }
    if id == 605064237 || id == 605092472 {
        if id == 605064237 {
            size *= 0.86;
        }
        title.stroke_width = title.stroke_width.max(0.004);
        if let Some((first, _)) = title.content.split_once('\n') {
            let end = first.chars().count() as u32;
            if end > 0
                && p["isTextColorChangedByUser"] != true
                && p["highlightTexts"].as_array().is_none_or(Vec::is_empty)
            {
                let fill = if id == 605064237 {
                    "#20cdff"
                } else {
                    "#67edb8"
                };
                title.runs.push(TextRun {
                    start: 0,
                    end: if id == 605092472 { end.min(2) } else { end },
                    color: color(&json!(fill)),
                    ..Default::default()
                });
            }
        }
    }
    if id == 605126314 {
        // The package supplies these defaults even when saved textColor
        // contains the pre-shader fill. User overrides take precedence.
        if p["isTextColorChangedByUser"] != true {
            title.color = Color {
                r: 151,
                g: 48,
                b: 35,
                a: 255,
            };
        }
        if p["showStroke"].is_null() {
            title.stroke_color = Color::WHITE;
            title.stroke_width = 0.0042;
        }
        if p["isBold"].is_null() {
            title.font_weight = 900.;
        }
        if p["showShadow"].is_null() && p["showGlow"].is_null() {
            title.shadow = false;
        }
        size = (size * 1.42).min(0.16);
    }
    if !matches!(
        id,
        605176156 | 605000997 | 605000998 | 605095077 | 605033451
    ) {
        let tracking = (num(&p["textWordSpacing"], 0.) / 1000.).clamp(-0.15, 0.3);
        let units = width_units(&title.content, tracking);
        let x = look.picture.offset_x.value;
        let free =
            if int(&b["type"]) == Some(9) && int(&b["fixedPositionType"]).is_some_and(|v| v > 0) {
                let edge = num(&b["fixedPosition"], 0.) - 0.5;
                (x - edge).abs().max(0.03).min(0.49 - x.abs())
            } else {
                0.49 - x.abs()
            };
        title.font_size = if id == 605126314 {
            let edge = num(&b["fixedPosition"], -1.) - 0.5;
            let available = match int(&b["fixedPositionType"]) {
                Some(1) if edge >= -0.5 && edge < x => free.min(x - edge),
                Some(2) if edge <= 0.5 && edge > x => free.min(edge - x),
                _ => free,
            };
            let width = (2. * available.max(0.) * aspect - 2. * title.stroke_width).max(0.001);
            size.min(width / units)
        } else {
            size.min((2. * free.max(0.095) * aspect / units).max(0.012))
        };
        title.tracking = tracking * title.font_size;
        let half = title.font_size * units / (2. * aspect);
        let bound = (0.49 - half).max(0.);
        if !matches!(int(&b["type"]), Some(9 | 4)) {
            look.picture.offset_x.value = x.clamp(-bound, bound);
        }
    }
}

/// Apply the measured STM0213 baseline correction after package line metrics
/// have been applied. The first Chinese row is high by 0.018 canvas units on
/// the reference 16:9 composition, while the English row already aligns.
pub(super) fn bilingual_baseline(b: &Value, row: usize, rows: usize, look: &mut Look) {
    if int(&b["type"]) == Some(9) && int(material(b)) == Some(605149480) && rows >= 2 && row == 0 {
        look.picture.offset_y.value += 0.018;
    }
}

// Word ranges and accepted runs are ordered and non-overlapping.
fn mark_keywords(title: &mut Title) {
    let mut runs = title.runs.iter().peekable();
    for w in &mut title.words {
        while runs.peek().is_some_and(|r| r.end <= w.from) {
            runs.next();
        }
        w.keyword = runs.peek().is_some_and(|r| r.start < w.to);
    }
}

pub(super) fn highlights(p: &Value, title: &mut Title, audit: &mut Audit) -> Result<(), String> {
    let marks = list(p, "highlightTexts")?;
    if marks.is_empty() {
        return Ok(());
    }
    let chars = title.content.chars().count();
    let mut occupied = BTreeMap::new();
    for mark in marks {
        let text = mark
            .as_str()
            .or_else(|| mark["text"].as_str())
            .unwrap_or("");
        let range = if let (Some(start), Some(length)) = (int(&mark["start"]), int(&mark["length"]))
        {
            start.checked_add(length).map(|end| (start, end))
        } else if !text.is_empty() {
            // Explicit ranges never need a full-text scan. Bound only the
            // repeated searches for marks that have no index.
            let Some(left) = audit
                .budget
                .text_search_bytes
                .checked_sub(title.content.len())
            else {
                audit.warn("Keyword text search budget reached; unindexed highlights skipped");
                continue;
            };
            audit.budget.text_search_bytes = left;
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
        // Preserve source precedence even when the ranges are out of order.
        if occupied
            .range(..end)
            .next_back()
            .is_some_and(|(_, &to)| to > start)
        {
            audit.warn("Overlapping highlight skipped");
            continue;
        }
        occupied.insert(start, end);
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
    }
    title.runs.sort_by_key(|r| r.start);
    mark_keywords(title);
    Ok(())
}
