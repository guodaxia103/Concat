// SPDX-License-Identifier: AGPL-3.0-or-later

//! Speech and display spans are independent. Never trim one title to
//! the next title's onset: two or three phrases may be visible together.
use super::*;
use concat_doc::model::{Color, TimedWord, Title};
mod layout;
mod motion;
mod style;
pub(super) use style::width_units;
#[cfg(test)]
mod tests;

pub(super) fn fonts(
    t: &Value,
    doc: &mut Document<Model>,
    resolve: &mut impl FnMut(&str) -> Option<(String, String)>,
    audit: &mut Audit,
) -> Result<BTreeMap<String, String>, String> {
    let mut seen = BTreeSet::new();
    let mut families = BTreeMap::new();
    for b in list(t, "bubbles")? {
        if !visible(b) {
            continue;
        }
        for p in pieces(b)? {
            let Some(id) = p["fontID"].as_str().filter(|s| !s.is_empty() && *s != "0") else {
                continue;
            };
            if !seen.insert(id) {
                continue;
            }
            if seen.len() > 128 {
                return Err("Too many fonts".into());
            }
            if let Some((family, path)) = resolve(id) {
                command(
                    doc,
                    Command::AddFont {
                        family: family.clone(),
                        path,
                    },
                )?;
                families.insert(id.to_owned(), family);
            } else {
                audit.warn("Missing local font, using system fallback");
            }
        }
    }
    Ok(families)
}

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
    // Several pieces may reference one long splitSentence. Compare against
    // this piece as we go instead of rebuilding the full sentence per piece.
    let mut remaining = text;
    let mut offset = 0;
    for unit in sentence["showWordList"].as_array()? {
        let s = unit["word"].as_str()?;
        remaining = remaining.strip_prefix(s)?;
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
    remaining.is_empty().then_some(words)
}

// Inspect the union in parent time. Reciprocal links, duplicate references
// and overlaps describe the same visible time and must not count twice.
fn parent_coverage(
    parent: &Value,
    intervals: &mut [(i64, i64)],
    audit: &mut Audit,
) -> Result<(), String> {
    let rec = audit.record(parent, "sentence", "parent-only")?;
    let row = &mut audit.records[rec];
    let coverage = if let Ok((a, b)) = span(parent) {
        intervals.sort_unstable();
        let mut cursor = a;
        let mut missing = 0;
        for (start, end) in intervals.iter().copied().chain([(b, b)]) {
            let start = start.min(b);
            if start > cursor {
                if missing == 0 {
                    row["firstGapMs"] = json!([cursor, start]);
                }
                missing += start - cursor;
            }
            cursor = cursor.max(end);
            if cursor >= b {
                break;
            }
        }
        row["uncoveredMs"] = json!(missing);
        if missing == 0 {
            "full"
        } else if missing == b - a {
            "disjoint"
        } else {
            "partial"
        }
    } else {
        "unknown"
    };
    row["childCoverage"] = json!(coverage);
    if coverage != "full" {
        audit.warn("Check parent sentence coverage against visible child captions");
    }
    Ok(())
}

pub(super) fn read(
    t: &Value,
    frame: &Frame,
    out: &mut Vec<Placement>,
    audit: &mut Audit,
    families: &BTreeMap<String, String>,
    local: &mut dyn Resources,
) -> Result<(), String> {
    let all = list(t, "bubbles")?;
    let mut children = BTreeMap::<&str, Vec<(i64, i64)>>::new();
    let mut covered = BTreeMap::<&str, Vec<(i64, i64)>>::new();
    // The same ID can occur on multiple bubbles. Bound the expanded join,
    // including both directions of every association.
    let mut links = 400_000;
    for b in all {
        if int(&b["type"]) == Some(9)
            && visible(b)
            && pieces(b)?.iter().any(|p| {
                p["isVisible"] != false && p["text"].as_str().is_some_and(|s| !s.trim().is_empty())
            })
        {
            let interval = span(b)?;
            if let Some(id) = b["itemId"].as_str() {
                children.entry(id).or_default().push(interval);
            }
            for parent in list(b, "bubbleMapIDs")?.iter().filter_map(Value::as_str) {
                Budget::take(&mut links, 1, "caption links")?;
                covered.entry(parent).or_default().push(interval);
            }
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
            audit.record(b, role, "disabled")?;
            continue;
        }
        if kind == 4 {
            let reverse = b["itemId"]
                .as_str()
                .and_then(|id| covered.get(id))
                .map(Vec::as_slice)
                .unwrap_or_default();
            Budget::take(&mut links, reverse.len(), "caption links")?;
            let mut intervals = reverse.to_vec();
            for id in list(b, "bubbleMapIDs")?.iter().filter_map(Value::as_str) {
                if let Some(matches) = children.get(id) {
                    Budget::take(&mut links, matches.len(), "caption links")?;
                    intervals.extend_from_slice(matches);
                }
            }
            if !intervals.is_empty() {
                parent_coverage(b, &mut intervals, audit)?;
                continue;
            }
        }
        let parts: Vec<_> = pieces(b)?
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                p["isVisible"] != false && p["text"].as_str().is_some_and(|s| !s.trim().is_empty())
            })
            .collect();
        if parts.is_empty() {
            if kind == 2 {
                continue;
            }
            audit.record(b, role, "not-rendered")?;
            audit.warn("Textless bubble not rendered");
            continue;
        }
        let (start, end) = span(b)?;
        let z = &b["bubbleFormula"];
        let rec = audit.record(b, role, "editable-static")?;
        audit.records[rec]["material"] = material(b).clone();
        audit.records[rec]["formula"] = b["subtitleFormula"]["formulaID"].clone();
        audit.records[rec]["behindHuman"] = json!(b["isBehindHuman"] == true);
        audit.records[rec]["autoPosition"] = json!(b["needAutoAjustPosition"] == true);
        audit.warn("Font metrics, glow and text motion are approximations.");
        audit.records[rec]["center"] = json!([z["relativeCenterX"], z["relativeCenterY"]]);
        audit.records[rec]["pieces"] = json!([]);
        let lines = int(material(b))
            .and_then(|id| u64::try_from(id).ok())
            .map(|id| local.lines(id))
            .unwrap_or_default();
        audit.records[rec]["packageLines"] = json!(lines.len());
        for (row, (idx, p)) in parts.iter().enumerate() {
            audit.budget.item()?;
            audit.budget.report()?; // The piece's layout and motion summary.
            let text = p["text"].as_str().unwrap_or_default();
            let sf = &b["subtitleFormula"];
            let sentence = if sf["splitSentence"].is_object() {
                &sf["splitSentence"]
            } else {
                &sf["subtitleASRs"][*idx]["sentence"]
            };
            let timed = words(sentence, text, start, end);
            let missing_timing =
                timed.is_none() && (kind == 9 || sentence["showWordList"].is_array());
            if missing_timing {
                audit.warn("Some words lack matching timing. Kept static text.");
            }
            let mut look = Look::default();
            let family = families
                .get(p["fontID"].as_str().unwrap_or_default())
                .map(String::as_str)
                .unwrap_or("Microsoft YaHei");
            let mut title = Title {
                content: text.to_owned(),
                words: timed.unwrap_or_default(),
                font_family: family.to_owned(),
                ..Title::default()
            };
            style::highlights(p, &mut title, audit)?;
            if p["isVertical"] == true {
                style::vertical(&mut title);
            }
            let dropped_highlights = list(p, "highlightTexts")?
                .len()
                .saturating_sub(title.runs.len());
            if dropped_highlights > 0 {
                audit.warn("Unmatched, overlapping or whitespace-only highlight skipped");
            }
            style::style(b, p, row, parts.len(), frame, &mut title, &mut look);
            style::package(b, p, *idx, frame, &lines, &mut title, &mut look);
            // Keep the measured bilingual baseline in the item geometry, not
            // as a viewport-only nudge.
            style::bilingual_baseline(b, row, parts.len(), &mut look);
            let stages = motion::apply(b, p, &mut title, &mut look.picture, end - start, audit)?;
            if stages
                .as_array()
                .is_some_and(|a| a.iter().any(|s| s["status"] == "applied"))
            {
                audit.records[rec]["status"] = json!("editable-animated");
            }
            audit.records[rec]["pieces"].as_array_mut().ok_or("Missing text report")?.push(json!({
                "timingMismatch":missing_timing,"skippedHighlights":dropped_highlights,
                "index":idx,"family":family,"size":title.font_size,"words":title.words.len(),"highlights":title.runs.len(),
                "center":[look.picture.offset_x.value+0.5,look.picture.offset_y.value+0.5],"motion":stages
            }));
            out.push(Placement {
                record: rec,
                group: match (b["isBehindHuman"] == true, caption) {
                    (true, true) => Group::BehindCaption,
                    (true, false) => Group::BehindTitle,
                    (false, true) => Group::Caption,
                    (false, false) if kind == 12 => Group::Card,
                    (false, false) => Group::Title,
                },
                layer: int(&b["layerIndex"]).unwrap_or(0),
                start,
                end,
                content: Content::Title(title),
                look,
            });
        }
    }
    layout::arrange(out, audit)
}
