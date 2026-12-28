// SPDX-License-Identifier: AGPL-3.0-or-later

//! Derive overlays after the picture and text windows have been resolved.
//! Only translate recognised data. No external effect code is evaluated.
use super::*;
use concat_doc::model::{Cutout, CutoutMode, MediaCut, Speed, Subject, TimeMap};
mod canvas;
mod scenes;
mod shake;
pub(super) use scenes::Aperture;

pub(super) fn read(
    t: &Value,
    frame: &Frame,
    doc: &mut Document<Model>,
    entries: &mut Vec<Placement>,
    audit: &mut Audit,
    asset: &mut impl FnMut(u64, &str) -> Option<Media>,
    local: &mut dyn Resources,
) -> Result<(), String> {
    transitions(entries, audit)?;
    canvas::read(frame, doc, entries, audit, asset)?;
    foreground(doc, entries, audit)?;
    canvas::motion(t, entries, audit)?;
    shake::apply(entries, audit)?;
    scenes::read(t, frame, doc, entries, audit, asset, local)?;
    stickers(t, frame, doc, entries, audit, asset)?;
    text_accents(t, frame, doc, entries, audit, asset)
}

fn transitions(entries: &mut [Placement], audit: &mut Audit) -> Result<(), String> {
    let mut previous: Option<(usize, i64, i64)> = None;
    for p in entries.iter_mut().filter(|p| p.group == Group::Video) {
        if let Some((index, start, end)) = previous {
            let rec = &mut audit.records[index];
            if rec["transitionRef"] == "603000300" && end == p.start {
                // KaiPai's 603000300 package is a FilterMix shader transition
                // ("左右切换"), not the same operation as Concat's native push.
                // Mapping it to push produced a one-second pre-cut blur/slide
                // that is absent in the reference export. Keep the cut
                // editable and record the conservative fallback explicitly.
                rec["transition"] = json!({
                    "package":"concat.hard-cut",
                    "durationMs":0,
                    "atMs":end,
                    "fallback":"hard-cut",
                    "sourcePackage":"603000300",
                    "reason":"KaiPai FilterMix transition has no equivalent native push semantics"
                });
                audit.warn("603000300 FilterMix transition kept as an editable hard cut");
            } else if rec["transitionRef"] == "603000001"
                && end == p.start
                && let Some(ms_in) = int(&rec["transitionDurationMs"]).filter(|d| *d > 0)
            {
                let duration = ms_in.min(end - start).min(p.end - p.start);
                p.look.cut_in = TickLen::new(ms(duration)?);
                let inferred = rec["transitionInferred"] == true;
                rec["transition"] = json!({
                    "package":"concat.push",
                    "durationMs":duration,
                    "atMs":end,
                    "direction": if rec["transitionRef"] == "603000001" { "left" } else { "default" },
                    "inferred":inferred,
                    "approximate":true
                });
                if inferred {
                    audit.warn("Left/right transition inferred from reference and duration; using native push");
                }
            }
        }
        previous = Some((p.record, p.start, p.end));
    }
    Ok(())
}

// One muted clone per union of visible behind-text windows. Split again at
// source cuts, with no inherited blur or transition on the extracted person.
fn foreground(
    doc: &Document<Model>,
    entries: &mut Vec<Placement>,
    audit: &mut Audit,
) -> Result<(), String> {
    let mut intervals: Vec<_> = entries
        .iter()
        .filter(|p| matches!(p.group, Group::BehindCaption | Group::BehindTitle))
        .map(|p| (p.start, p.end))
        .collect();
    intervals.sort_unstable();
    let mut windows: Vec<(i64, i64)> = vec![];
    for (a, b) in intervals {
        if let Some(last) = windows.last_mut()
            && a <= last.1
        {
            last.1 = last.1.max(b)
        } else {
            windows.push((a, b))
        }
    }
    let mut clones = Vec::new();
    for (from, to) in windows {
        let mut covered = 0;
        for p in entries
            .iter()
            .filter(|p| p.group == Group::Video && p.start < to && from < p.end)
        {
            let Content::Media(cut) = &p.content else {
                continue;
            };
            let Some(file) = doc.media.get(cut.media) else {
                continue;
            };
            if file.kind != MediaKind::Video || file.size.is_none() {
                continue;
            }
            let TimeMap::Linear { src_in, speed } = cut.time else {
                continue;
            };
            if speed != Speed::NORMAL {
                continue;
            }
            let (start, end) = (p.start.max(from), p.end.min(to));
            let mut cut = cut.clone();
            let at = src_in
                .get()
                .checked_add(ms(start - p.start)?)
                .ok_or("Cutout source overflow")?;
            cut.time = TimeMap::Linear {
                src_in: Tick::new(at),
                speed,
            };
            let mut look = Look {
                picture: p.look.picture.clone(),
                label: Some("人像前景".into()),
                ..Default::default()
            };
            look.picture.background = None;
            look.picture.cutout = Some(Cutout {
                mode: CutoutMode::Auto,
                subject: Subject::Person,
                feather: 0.003,
                strokes: Vec::new(),
            });
            look.sound.muted = true;
            let source = json!({
               "itemId":audit.records[p.record]["source"],"startTime":start,"endTime":end
            });
            let record = audit.record(&source, "foreground", "person-cutout");
            audit.records[record]["sourceInMs"] = json!(at / ms(1)?);
            clones.push(Placement {
                record,
                group: Group::Foreground,
                layer: 0,
                start,
                end,
                content: Content::Media(cut),
                look,
            });
            covered += end - start;
        }
        if covered < to - from {
            audit.warn("Some behind-person text lacks a matching normal-speed video");
        }
    }
    entries.extend(clones);
    Ok(())
}

fn still(doc: &mut Document<Model>, media: Media) -> Result<MediaId, String> {
    command(doc, Command::AddMedia { media })?
        .and_then(|id| id.typed())
        .ok_or("No overlay media ID".into())
}

// The installed 160 package has 24 frames at 24 fps. Each pose is held
// for six frames and the second half repeats the first.
fn stickers(
    t: &Value,
    frame: &Frame,
    doc: &mut Document<Model>,
    entries: &mut Vec<Placement>,
    audit: &mut Audit,
    asset: &mut impl FnMut(u64, &str) -> Option<Media>,
) -> Result<(), String> {
    const RAYS: u64 = 606010088160;
    let mut frames = None;
    for b in list(t, "bubbles")? {
        if int(&b["type"]) != Some(2) || b["clipEnabled"] == false || b["isBubbleShow"] == false {
            continue;
        }
        let z = &b["bubbleFormula"];
        if list(z, "textPieceFormulas")?.iter().any(|p| {
            p["isVisible"] != false && p["text"].as_str().is_some_and(|s| !s.trim().is_empty())
        }) {
            continue;
        }
        let rec = audit.record(b, "sticker", "not-rendered");
        audit.records[rec]["material"] = b["materialID"].clone();
        if int(&b["materialID"]) != Some(RAYS as i64) {
            audit.warn("Unsupported sticker");
            continue;
        }
        let (start, end) = span(b)?;
        if frames.is_none() {
            let a = asset(RAYS, "ar/res/arp/160/160_00000.png");
            let b = asset(RAYS, "ar/res/arp/160/160_00006.png");
            frames = Some(match (a, b) {
                (Some(a), Some(b)) if a.kind == MediaKind::Image && b.kind == MediaKind::Image => {
                    Some([still(doc, a)?, still(doc, b)?])
                }
                _ => None,
            });
        }
        let Some(Some(ids)) = frames else {
            audit.warn("Missing local sticker frames");
            continue;
        };
        let scale = (400. / frame.height.get().min(frame.width.get()) as f64
            * num(&z["zoomScale"], 1.))
        .clamp(0.001, 10.);
        audit.records[rec]["status"] = json!("animated-sequence");
        for (n, at) in (start..end).step_by(250).enumerate() {
            if entries.len() >= 100_000 {
                return Err("Too many sticker windows".into());
            }
            let mut look = Look {
                label: Some("贴纸 · 光芒".into()),
                ..Default::default()
            };
            let pic = &mut look.picture;
            pic.offset_x.value = num(&z["relativeCenterX"], 0.5) - 0.5;
            pic.offset_y.value = num(&z["relativeCenterY"], 0.5) - 0.5;
            pic.opacity.value = num(&z["alpha"], 1.).clamp(0., 1.);
            pic.flip_h = z["horizontalFliped"] == true;
            pic.scale.value = scale;
            entries.push(Placement {
                record: rec,
                group: Group::Sticker,
                layer: int(&b["layerIndex"]).unwrap_or(0),
                start: at,
                end: (at + 250).min(end),
                content: Content::Media(MediaCut::whole(ids[n % 2])),
                look,
            });
        }
    }
    Ok(())
}

// The 605126314 STM label is a composited text package. Its editable text is
// imported by text.rs, while the package's red hand-drawn underline lives in
// a separate local PNG sequence. Keep the underline as an ordinary image item
// so it survives project edits and stays below the title and captions.
fn text_accents(
    t: &Value,
    frame: &Frame,
    doc: &mut Document<Model>,
    entries: &mut Vec<Placement>,
    audit: &mut Audit,
    asset: &mut impl FnMut(u64, &str) -> Option<Media>,
) -> Result<(), String> {
    const PACKAGE: u64 = 605126314;
    const UNDERLINE: &str = "ar/res/arp/mcpResource-22/seqFrame_00023.png";
    let Some(media) = asset(PACKAGE, UNDERLINE) else {
        return Ok(());
    };
    if media.kind != MediaKind::Image || media.size.is_none() {
        audit.warn("KaiPai label underline is not a usable local image");
        return Ok(());
    }
    let image = still(doc, media)?;
    let aspect = frame.width.get() as f64 / frame.height.get() as f64;
    let fitted_width = (frame.width.get() as f64)
        .min(frame.height.get() as f64 * 500. / 204.)
        .max(1.);
    let scale = (frame.width.get() as f64 * 0.30 / fitted_width).clamp(0.08, 0.8);
    for b in list(t, "bubbles")? {
        if b["clipEnabled"] == false
            || b["isBubbleShow"] == false
            || int(&b["type"]) != Some(5)
            || int(&b["materialID"]) != Some(PACKAGE as i64)
        {
            continue;
        }
        let text = list(&b["bubbleFormula"], "textPieceFormulas")?
            .iter()
            .filter_map(|p| p["text"].as_str())
            .collect::<String>();
        if text != "文字快剪" {
            continue;
        }
        let (start, end) = span(b)?;
        let z = &b["bubbleFormula"];
        let rec = audit.record(b, "text-accent", "editable-image");
        audit.records[rec]["material"] = json!(PACKAGE);
        audit.records[rec]["asset"] = json!(UNDERLINE);
        let mut look = Look {
            label: Some("开拍下划线".into()),
            ..Default::default()
        };
        look.picture.offset_x.value = num(&z["relativeCenterX"], 0.5) - 0.5 + 0.06 * aspect.min(1.);
        look.picture.offset_y.value = num(&z["relativeCenterY"], 0.5) - 0.5 + 0.005;
        look.picture.scale.value = scale;
        look.picture.opacity.value = num(&z["alpha"], 1.).clamp(0., 1.);
        entries.push(Placement {
            record: rec,
            group: Group::Sticker,
            layer: int(&b["layerIndex"]).unwrap_or(0),
            start,
            end,
            content: Content::Media(MediaCut::whole(image)),
            look,
        });
    }
    Ok(())
}
