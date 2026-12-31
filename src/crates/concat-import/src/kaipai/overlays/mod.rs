// SPDX-License-Identifier: AGPL-3.0-or-later

//! Derive overlays after the picture and text windows have been resolved.
//! Only translate recognised data. No external effect code is evaluated.
use super::*;
use concat_doc::model::{Cutout, CutoutMode, MediaCut, Speed, Subject, TimeMap};
mod canvas;
mod scenes;
mod shake;
pub(super) use scenes::Aperture;
pub(super) use shake::split_shake;

pub(super) fn read(
    t: &Value,
    frame: &Frame,
    doc: &mut Document<Model>,
    entries: &mut Vec<Placement>,
    audit: &mut Audit,
    asset: &mut impl FnMut(u64, &str) -> Result<Option<Media>, String>,
    local: &mut dyn Resources,
) -> Result<(), String> {
    transitions(entries, audit)?;
    canvas::read(frame, doc, entries, audit, asset)?;
    foreground(doc, entries, audit)?;
    canvas::motion(t, entries, audit)?;
    scenes::read(t, frame, doc, entries, audit, asset, local)?;
    stickers(t, frame, doc, entries, audit, asset)?;
    text_accents(frame, doc, entries, audit, asset)
}

fn transitions(entries: &mut [Placement], audit: &mut Audit) -> Result<(), String> {
    // media::read emits the clips in time order. Do not guess a lane if
    // either shot participates in an overlap.
    let mut videos: Vec<_> = entries
        .iter_mut()
        .filter(|p| p.group == Group::Video)
        .collect();
    let mut furthest = 0;
    let mut ambiguous = BTreeSet::new();
    for (i, p) in videos.iter().enumerate() {
        if p.start < furthest || videos.get(i + 1).is_some_and(|next| next.start < p.end) {
            ambiguous.insert(p.record);
        }
        furthest = furthest.max(p.end);
    }
    for i in 0..videos.len() {
        let (before, after) = videos.split_at_mut(i + 1);
        let a = &mut *before[i];
        let rec = &mut audit.records[a.record];
        if rec["transitionRef"].is_null() {
            continue;
        }
        let end = a.end;
        let fallback = match after.first_mut() {
            _ if ambiguous.contains(&a.record) => "overlapping-shots",
            None => "no-next-shot",
            Some(p) if ambiguous.contains(&p.record) => "overlapping-shots",
            Some(p) if end != p.start => "gap",
            Some(_) if rec["transitionCapability"]["handler"] == "concat.transition.hard-cut" => {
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
                continue;
            }
            Some(p)
                if rec["transitionCapability"]["handler"] == "concat.transition.push"
                    && int(&rec["transitionDurationMs"]).is_some_and(|d| d > 0) =>
            {
                let duration = int(&rec["transitionDurationMs"])
                    .unwrap_or_default()
                    .min(end - a.start)
                    .min(p.end - p.start);
                p.look.cut_in = TickLen::new(ms(duration)?);
                let inferred = rec["transitionInferred"] == true;
                rec["transition"] = json!({
                    "package":"concat.push",
                    "durationMs":duration,
                    "atMs":end,
                    "direction": "left",
                    "inferred":inferred,
                    "approximate":true
                });
                if inferred {
                    audit.warn("Left/right transition inferred from reference and duration; using native push");
                }
                continue;
            }
            Some(p) if rec["transitionCapability"]["handler"] == "concat.transition.blur-shake" => {
                if shake::apply(a, p, rec) {
                    continue;
                }
                "short-shot"
            }
            _ if rec["transitionCapability"]["handler"] == "concat.transition.push" => {
                "invalid-duration"
            }
            _ => "unsupported-transition",
        };
        rec["transition"] = json!({"package":"concat.hard-cut","atMs":end,"durationMs":0,"fallback":"hard-cut","reason":fallback});
        audit.warn("Unmatched transition reference kept as a hard cut");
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
    let mut videos: Vec<_> = entries
        .iter()
        .filter_map(|p| {
            if p.group != Group::Video {
                return None;
            }
            let Content::Media(cut) = &p.content else {
                return None;
            };
            let file = doc.media.get(cut.media)?;
            let TimeMap::Linear { src_in, speed } = cut.time else {
                return None;
            };
            (file.kind == MediaKind::Video && file.size.is_some() && speed == Speed::NORMAL)
                .then_some((p, cut, src_in))
        })
        .collect();
    videos.sort_by_key(|(p, _, _)| p.start);
    let mut videos = videos.into_iter().peekable();
    let mut live = Vec::new();
    let mut clones = Vec::new();
    // Windows are disjoint. Each source enters and leaves once. All other
    // visits correspond to actual clones charged to the plan.
    for (from, to) in windows {
        let mut covered = 0;
        while videos.peek().is_some_and(|(p, _, _)| p.start < to) {
            live.push(videos.next().unwrap());
        }
        live.retain(|(p, _, _)| p.end > from);
        for &(p, cut, src_in) in &live {
            audit.budget.item()?;
            let (start, end) = (p.start.max(from), p.end.min(to));
            let record = audit.derived(p.record, start, end, "foreground", "person-cutout")?;
            let mut cut = cut.clone();
            let at = src_in
                .get()
                .checked_add(ms(start - p.start)?)
                .ok_or("Cutout source overflow")?;
            cut.time = TimeMap::Linear {
                src_in: Tick::new(at),
                speed: Speed::NORMAL,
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
            covered = (covered + end - start).min(to - from);
        }
        if covered < to - from {
            audit.warn("Some behind-person text lacks a matching normal-speed video");
        }
    }
    entries.extend(clones);
    Ok(())
}

// The installed 160 package has 24 frames at 24 fps. Each pose is held
// for six frames and the second half repeats the first.
fn stickers(
    t: &Value,
    frame: &Frame,
    doc: &mut Document<Model>,
    entries: &mut Vec<Placement>,
    audit: &mut Audit,
    asset: &mut impl FnMut(u64, &str) -> Result<Option<Media>, String>,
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
        let rec = audit.record(b, "sticker", "not-rendered")?;
        audit.records[rec]["material"] = material(b).clone();
        if int(material(b)) != Some(RAYS as i64) {
            audit.warn("Unsupported sticker");
            continue;
        }
        let (start, end) = span(b)?;
        if frames.is_none() {
            let a = asset(RAYS, "ar/res/arp/160/160_00000.png")?;
            let b = asset(RAYS, "ar/res/arp/160/160_00006.png")?;
            frames = Some(match (a, b) {
                (Some(a), Some(b)) if a.kind == MediaKind::Image && b.kind == MediaKind::Image => {
                    Some([audit.register_media(doc, a)?, audit.register_media(doc, b)?])
                }
                _ => None,
            });
        }
        let Some(Some(ids)) = frames else {
            audit.records[rec]["reason"] = json!("missing-local-frames");
            audit.warn("Missing local sticker frames");
            continue;
        };
        let scale = (400. / frame.height.get().min(frame.width.get()) as f64
            * num(&z["zoomScale"], 1.))
        .clamp(0.001, 10.);
        audit.records[rec]["status"] = json!("animated-sequence");
        for (n, at) in (start..end).step_by(250).enumerate() {
            audit.budget.item()?;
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
    frame: &Frame,
    doc: &mut Document<Model>,
    entries: &mut Vec<Placement>,
    audit: &mut Audit,
    asset: &mut impl FnMut(u64, &str) -> Result<Option<Media>, String>,
) -> Result<(), String> {
    const PACKAGE: u64 = 605126314;
    const UNDERLINE: &str = "ar/res/arp/mcpResource-22/seqFrame_00023.png";
    let mut fetched = None;
    let mut accents = Vec::new();
    let mut previous = None;
    for p in entries.iter() {
        let Content::Title(title) = &p.content else {
            continue;
        };
        let r = &audit.records[p.record];
        if previous == Some(p.record)
            || r["kind"] != "label"
            || int(&r["material"]) != Some(PACKAGE as i64)
        {
            continue;
        }
        // This package has one decoration, anchored to the first visible line.
        previous = Some(p.record);
        let rec = audit.derived(p.record, p.start, p.end, "text-accent", "not-rendered")?;
        audit.records[rec]["material"] = json!(PACKAGE);
        audit.records[rec]["asset"] = json!(UNDERLINE);
        audit.records[rec]["capability"] = audit.capability(PACKAGE);
        if fetched.is_none() {
            fetched = Some(match asset(PACKAGE, UNDERLINE)? {
                Some(media) if media.kind == MediaKind::Image && media.size.is_some() => {
                    Some(audit.register_media(doc, media)?)
                }
                _ => None,
            });
        }
        let Some(Some(image)) = fetched else {
            audit.records[rec]["reason"] = json!("missing-or-invalid-underline");
            audit.warn("Missing or invalid local label underline");
            continue;
        };
        let size = doc
            .media
            .get(image)
            .and_then(|m| m.size)
            .ok_or("Missing underline dimensions")?;
        let aspect = frame.width.get() as f64 / frame.height.get() as f64;
        let ratio = size.width.get() as f64 / size.height.get() as f64;
        let units = text::width_units(&title.content, title.tracking / title.font_size);
        let scale = (units * title.font_size / ratio.min(aspect)).clamp(0.001, 10.);
        let source = &p.look.picture;
        audit.budget.item()?;
        audit.budget.keys(
            source.offset_x.keys.len()
                + source.offset_y.keys.len()
                + source.scale.keys.len()
                + source.opacity.keys.len(),
        )?;
        let mut look = Look {
            label: Some("开拍下划线".into()),
            picture: source.clone(),
            ..Default::default()
        };
        let pic = &mut look.picture;
        let dy = title.font_size * 0.5;
        pic.offset_y.value += dy;
        for key in &mut pic.offset_y.keys {
            key.value += dy;
        }
        pic.scale.value *= scale;
        for key in &mut pic.scale.keys {
            key.value *= scale;
        }
        audit.records[rec]["status"] = json!("editable-image");
        audit.records[rec]["fallback"] = json!("representative-frame");
        audit.warn("Label underline uses a representative frame and estimated text width");
        accents.push(Placement {
            record: rec,
            group: Group::Sticker,
            layer: p.layer,
            start: p.start,
            end: p.end,
            content: Content::Media(MediaCut::whole(image)),
            look,
        });
    }
    entries.extend(accents);
    Ok(())
}
