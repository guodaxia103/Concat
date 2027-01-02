// SPDX-License-Identifier: AGPL-3.0-or-later
//! Adapt to the current speech clock. Only verified source items supply text.
//! Never bring a sample's subject, words, facial motion or media cuts across.
use super::*;

pub(super) fn caption(doc: &Model, item: &Item, locked: &HashSet<LaneId>) -> bool {
    doc.is_caption(item)
        && !locked.contains(&item.lane)
        && doc.lanes.get(item.lane).is_some_and(|l| l.visible)
        && matches!(&item.content,Content::Title(t) if !t.content.trim().is_empty())
}
pub(super) fn lane(d: &mut Draft<Model>, seq: SequenceId, top: bool) -> Result<LaneId> {
    let order = {
        let mut layers = d.lanes.index().of(seq);
        if top {
            OrderKey::between(layers.last().map(|r| r.1), None)
        } else {
            OrderKey::between(None, layers.next().map(|r| r.1))
        }
    }
    .ok_or("Lane limit")?;
    let id = d.mint()?;
    d.lanes.insert(id, Lane::new(seq, order))?;
    Ok(id)
}
fn add(d: &mut Draft<Model>, item: Item) -> Result<()> {
    let id = d.mint()?;
    d.items.insert(id, item)?;
    Ok(())
}
fn title(item: &Item) -> Option<&Title> {
    if let Content::Title(t) = &item.content {
        Some(t)
    } else {
        None
    }
}
pub(super) fn columns(t: &Title) -> f64 {
    t.content
        .lines()
        .map(|line| {
            line.chars()
                .map(|c| if c.is_ascii() { 0.56 } else { 1. })
                .sum::<f64>()
        })
        .fold(1., f64::max)
}
pub(super) fn fit(t: &mut Title, aspect: f64, width: f64) {
    let cols = columns(t);
    t.font_size = t
        .font_size
        .min(width * aspect / (cols.min(16.) * 1.32))
        .min(0.112);
    t.max_width = width;
}
// Measure simultaneous captions in canvas fractions. Preserve the anchor
// and the user's curves, reserving space for the other line and its outline.
pub(super) fn line_limits(cues: &[(ItemId, &Item)]) -> Vec<f64> {
    let mut sizes = vec![0.112_f64; cues.len()];
    for (i, (_, a)) in cues.iter().enumerate() {
        let Some(end) = a.end() else { continue };
        for (j, (_, b)) in cues.iter().enumerate().skip(i + 1) {
            if b.start >= end {
                break;
            }
            let gap = (a.picture.offset_y.value - b.picture.offset_y.value).abs();
            if gap > 0.001 {
                let limit = (gap * 0.60).max(0.012);
                sizes[i] = sizes[i].min(limit);
                sizes[j] = sizes[j].min(limit);
            }
        }
    }
    sizes
}

pub(super) fn fit_caption(t: &mut Title, aspect: f64, item: &Item, height: f64) {
    let x = &item.picture.offset_x;
    let offset = x
        .keys
        .iter()
        .map(|k| k.value.abs())
        .fold(x.value.abs(), f64::max);
    let scale = &item.picture.scale;
    let peak = scale
        .keys
        .iter()
        .map(|k| k.value.abs())
        .fold(scale.value.abs().max(1.), f64::max);
    let width = (0.91 - 2. * offset).clamp(0.05, 0.87) / peak;
    let before = t.font_size;
    fit(t, aspect, width);
    let y = &item.picture.offset_y;
    let edge = y
        .keys
        .iter()
        .map(|k| k.value.abs())
        .fold(y.value.abs(), f64::max);
    let vertical_limit = ((0.48 - edge) * 1.55).clamp(0.018, 0.16);
    let rows = t.content.lines().count().max(1) as f64;
    t.font_size = t.font_size.min(height.min(vertical_limit) / (rows * peak));
    let ratio = t.font_size / before;
    t.tracking *= ratio;
    t.stroke_width *= ratio;
    t.plate_padding_x *= ratio;
    t.plate_padding_y *= ratio;
    t.plate_radius *= ratio;
    // A fixed text block also stretches a coloured plate to the wrap width.
    // Let short captions use just the natural width of their glyphs.
    if t.content.chars().count() <= 16 {
        t.max_width = 0.;
    }
}

/// Fit a shelf preset to each existing caption. Locked captions still
/// reserve their space, but the caller only patches the editable lanes.
pub fn fitted_captions(doc: &Model, preset: &Title) -> Vec<(ItemId, LaneId, Title)> {
    let Some(seq) = doc.view.showing else {
        return vec![];
    };
    let Some(source) = doc.sequences.get(seq) else {
        return vec![];
    };
    let frame = &source.frame;
    let aspect = f64::from(frame.width.get()) / f64::from(frame.height.get());
    let locked = HashSet::new();
    let mut cues: Vec<_> = rows(doc, seq)
        .filter(|(_, item)| caption(doc, item, &locked))
        .collect();
    cues.sort_by_key(|(_, item)| item.start);
    let look = CaptionLook::of(preset, 0.);
    cues.iter()
        .zip(line_limits(&cues))
        .filter_map(|((id, item), height)| {
            let src = title(item)?;
            let mut fitted =
                look.title_for(src.content.clone(), src.runs.clone(), src.words.clone());
            fit_caption(&mut fitted, aspect, item, height);
            if src.words.is_empty() {
                fitted.word_looks = None;
            }
            Some((*id, item.lane, fitted))
        })
        .collect()
}

fn phrase(text: &str, limit: usize) -> String {
    text.trim_matches(|c: char| c.is_whitespace() || "。！？、，,.!?".contains(c))
        .chars()
        .take(limit)
        .collect()
}
// Rebase reference keys to the target caption's content clock. A short
// caption must settle before its end. Keep hand-keyed channels intact.
fn transfer(sample: &Item, target: &mut Item) -> bool {
    let mut copied = false;
    for (src, dst) in [
        (&sample.picture.scale, &mut target.picture.scale),
        (&sample.picture.opacity, &mut target.picture.opacity),
    ] {
        if !src.is_keyed() || dst.is_keyed() || src.value <= 0. || dst.value != 1. {
            continue;
        }
        let mut keys = Vec::new();
        for key in &src.keys {
            if key.at < sample.offset {
                continue;
            }
            let phase =
                (key.at - sample.offset).display_seconds() / sample.len.dur().display_seconds();
            if !(0.0..=1.0).contains(&phase) {
                continue;
            }
            let Some(delta) =
                TickDur::from_display_seconds(phase * target.len.dur().display_seconds())
            else {
                continue;
            };
            let mut k = key.clone();
            k.at = target.offset + delta;
            if keys.last().is_some_and(|prev: &Key<f64>| prev.at >= k.at) {
                continue;
            }
            keys.push(k);
        }
        if keys.len() >= 2 {
            dst.keys = keys;
            copied = true;
        }
    }
    copied
}

fn motion(item: &mut Item, amount: f64) {
    if !item.picture.scale.is_keyed() {
        let at = item.offset;
        let delta =
            TickDur::from_display_seconds((item.len.dur().display_seconds() * 0.4).min(0.20))
                .unwrap_or(TickDur::ZERO);
        if delta > TickDur::ZERO {
            let scale = item.picture.scale.value;
            item.picture.scale.keys = vec![
                Key::linear(at, scale * amount),
                Key::linear(at + delta, scale),
            ];
        }
    }
}
pub(super) fn highlight(t: &mut Title, accent: Color) {
    if !t.words.is_empty() {
        t.word_looks = Some(Box::new(WordLooks {
            spoken: WordLook {
                color: Some(accent),
                scale: Some(1.08),
                ..Default::default()
            },
            motion: Some(WordMotion {
                kind: WordMotionKind::Pop,
                seconds: 0.12,
            }),
            ..Default::default()
        }));
    }
    if !t.runs.is_empty() {
        return;
    }
    let chars: Vec<_> = t.content.chars().collect();
    let n = chars.len();
    if n < 3 {
        return;
    }
    let start = chars
        .iter()
        .position(|c| c.is_ascii_digit())
        .unwrap_or(n.saturating_sub(3));
    t.runs.push(TextRun {
        start: start as u32,
        end: (start + 3).min(n) as u32,
        color: Some(accent),
        ..Default::default()
    });
}
fn sound(d: &mut Draft<Model>, r: &Recipe, seq: SequenceId, end: Tick) -> Result<usize> {
    let Some((_, item)) = rows(&r.doc, r.seq).find(|(id, i)| {
        i.start == Tick::ZERO && r.roles.get(&id.to_string()).is_some_and(|s| s == "audio")
    }) else {
        return Ok(0);
    };
    let Content::Media(c) = &item.content else {
        return Ok(0);
    };
    let Some(m) = r
        .doc
        .media
        .get(c.media)
        .filter(|m| m.kind == MediaKind::Audio)
    else {
        return Ok(0);
    };
    let Ok(id) = asset(d, m) else { return Ok(1) };
    let track = lane(d, seq, false)?;
    let mut at = Tick::ZERO;
    for _ in 0..512 {
        if at >= end {
            return Ok(0);
        }
        let len = (end - at).to_len().ok_or("Invalid sound")?.min(item.len);
        let mut bed = Item::new(track, at, len, Content::Media(MediaCut::whole(id)));
        bed.name = m.name.clone();
        bed.sound.volume.value = 0.16;
        let fade = TickDur::from_display_seconds(0.50)
            .unwrap_or_default()
            .min(len.dur());
        if at == Tick::ZERO {
            bed.sound.fade_in = fade;
        }
        at = bed.end().ok_or("Invalid sound end")?;
        if at == end {
            bed.sound.fade_out = fade;
        }
        add(d, bed)?;
    }
    Ok(1)
}

pub(super) fn arrange(
    d: &mut Draft<Model>,
    doc: &Model,
    from: SequenceId,
    seq: SequenceId,
    r: &Recipe,
    style: usize,
    ids: &BTreeMap<ItemId, ItemId>,
    locked: &HashSet<LaneId>,
) -> Result<usize> {
    let frame = &doc.sequences.get(from).ok_or("Missing frame")?.frame;
    let aspect = f64::from(frame.width.get()) / f64::from(frame.height.get());
    let accent = r.accent.unwrap_or(
        [
            Color::rgb(255, 153, 201),
            Color::rgb(255, 227, 46),
            Color::rgb(95, 255, 188),
        ][style],
    );
    let reference = |role: &str| {
        rows(&r.doc, r.seq)
            .filter(move |(id, _)| r.roles.get(&id.to_string()).is_some_and(|k| k == role))
            .map(|(_, i)| i)
            .collect::<Vec<_>>()
    };
    let presets = reference("caption");
    let all = HashSet::new();
    let mut cues: Vec<_> = rows(doc, from)
        .filter(|(_, i)| caption(doc, i, &all))
        .collect();
    cues.sort_by_key(|(_, i)| i.start);
    let end = rows(doc, from)
        .filter_map(|(_, item)| item.end())
        .max()
        .ok_or("No content")?;
    let mut headings = Vec::new();
    let mut next = 0.;
    let mut prev = 0.;
    let anchors = r
        .anchors
        .or_else(|| placement::Anchors::reference(&presets));
    let poses = placement::positions(&cues, anchors, aspect, |item| {
        placement::movable(doc, item, locked)
    });
    for ((id, item), (_, position)) in cues.iter().zip(poses) {
        if locked.contains(&item.lane) {
            continue;
        }
        let t = title(item).ok_or("No words")?;
        let at = item.start.display_seconds();
        let count = t.content.chars().count();
        let strong = at >= next
            && count >= 4
            && (headings.is_empty()
                || at - prev > 0.20
                || at - next > 2.
                || t.content
                    .chars()
                    .any(|c| c.is_ascii_digit() || "一二三！?".contains(c)));
        if strong {
            headings.push((
                item.start,
                phrase(&t.content, if aspect < 1. { 8 } else { 12 }),
            ));
            next = at + [8., 6., 11.][style];
        }
        prev = item.end().ok_or("Caption overflow")?.display_seconds();
        let (reference_item, sample) = presets
            .iter()
            .filter_map(|i| Some((i, title(i)?)))
            .min_by_key(|(i, s)| {
                let emphasis = i.picture.offset_x.value.abs() > 0.12;
                (
                    emphasis != strong,
                    s.content.chars().count().abs_diff(count),
                )
            })
            .ok_or("Missing style")?;
        let mut look = Title {
            content: t.content.clone(),
            words: t.words.clone(),
            runs: t.runs.clone(),
            ..sample.clone()
        };
        look.word_looks = None;
        // The chosen reference may already have been shrunk to fit its
        // original line. Fit the replacement text afresh on narrow frames.
        if aspect <= 1. && count <= 12 {
            look.font_size = look.font_size.max(0.040);
        }
        let mut pose = position.item;
        if !transfer(reference_item, &mut pose) && !pose.picture.opacity.is_keyed() {
            motion(&mut pose, if strong { 0.82 } else { 0.94 });
        }
        fit_caption(&mut look, aspect, &pose, position.height);
        if r.highlights != Some(0) && (strong || !look.words.is_empty()) {
            highlight(&mut look, accent);
        }
        d.items.update(ids[id], |out| {
            out.content = Content::Title(look);
            out.picture = pose.picture;
        })?;
    }
    if headings.is_empty()
        && let Some((_, cue)) = cues.iter().find(|(_, item)| !locked.contains(&item.lane))
    {
        headings.push((cue.start, phrase(&title(cue).ok_or("No text")?.content, 10)));
    }
    let opening = reference("title");
    let labels = reference(if style == 2 { "label" } else { "emphasis" });
    // A project can already have its own top banner. Never draw a second
    // headline over it, even when the other title is on a locked lane.
    let occupied: Vec<_> = rows(doc, from)
        .filter(|(_, item)| {
            title(item).is_some()
                && item.picture.offset_y.value <= -0.15
                && doc.lanes.get(item.lane).is_some_and(|lane| lane.visible)
        })
        .filter_map(|(_, item)| Some((item.start, item.end()?)))
        .collect();
    let mut heading_lane = None;
    for (i, (start, text)) in headings.iter().enumerate() {
        if text.is_empty() {
            continue;
        }
        let source = if i == 0 {
            opening.first()
        } else {
            labels.first().or(opening.first())
        };
        let Some(preset) = source.and_then(|i| title(i)) else {
            continue;
        };
        let mut t = Title {
            content: text.clone(),
            words: vec![],
            runs: vec![],
            word_looks: None,
            ..preset.clone()
        };
        fit(&mut t, aspect, 0.80);
        let at = if i == 0 && start.display_seconds() < 4. {
            Tick::ZERO
        } else {
            *start
        };
        let len = (*start - at
            + TickDur::from_display_seconds(if i == 0 { 2.6 } else { 1.55 }).ok_or("Duration")?)
        .min(end - at)
        .to_len()
        .ok_or("Heading")?;
        let until = at.checked_add(len).ok_or("Heading exceeds timeline")?;
        if occupied
            .iter()
            .any(|&(begin, stop)| begin < until && at < stop)
        {
            continue;
        }
        let track = match heading_lane {
            Some(id) => id,
            None => {
                let id = lane(d, seq, true)?;
                heading_lane = Some(id);
                id
            }
        };
        let mut heading = Item::new(track, at, len, Content::Title(t));
        heading.name = text.clone();
        heading.picture.offset_y.value = if i == 0 { -0.34 } else { -0.30 };
        motion(&mut heading, 0.78);
        add(d, heading)?;
    }
    // Choose the bottom visible picture lane before testing locks or keyframes.
    // A protected main clip must never redirect the motion to an overlay.
    let main = rows(doc, from).find_map(|(_, i)| {
        let Content::Media(c) = &i.content else {
            return None;
        };
        (c.take == Take::Whole
            && doc.lanes.get(i.lane)?.visible
            && doc.media.get(c.media)?.kind == MediaKind::Video)
            .then_some(i.lane)
    });
    let mut music = false;
    for (id, item) in rows(doc, from) {
        let Content::Media(c) = &item.content else {
            continue;
        };
        let Some(m) = doc.media.get(c.media) else {
            continue;
        };
        if m.kind == MediaKind::Audio {
            music = true
        }
        if r.camera_peaks.is_empty()
            || Some(item.lane) != main
            || c.take != Take::Whole
            || item.picture.offset_x != Animated::fixed(0.)
            || item.picture.offset_y != Animated::fixed(0.)
            || m.kind != MediaKind::Video
            || locked.contains(&item.lane)
            || item.picture.scale.is_keyed()
            || item.picture.scale.value != 1.0
        {
            continue;
        }
        let keys = camera(
            item,
            headings
                .iter()
                .map(|h| h.0)
                .zip(r.camera_peaks.iter().copied()),
        )?;
        d.items.update(ids[&id], |i| {
            i.picture.scale.keys = keys;
        })?;
    }
    if !music { sound(d, r, seq, end) } else { Ok(0) }
}

fn camera(item: &Item, starts: impl Iterator<Item = (Tick, f64)>) -> Result<Vec<Key<f64>>> {
    let stop = item.end().ok_or("Invalid clip duration")?;
    let mut keys = Vec::new();
    for (at, peak) in starts {
        if at < item.start || at >= stop {
            continue;
        }
        let span = (stop - at).display_seconds().min(2.4);
        if span < 0.5 {
            continue;
        }
        for (phase, scale) in [(0., 1.), (0.16, peak), (0.85, peak), (1., 1.)] {
            let pos = item.offset
                + (at - item.start)
                + TickDur::from_display_seconds(span * phase).ok_or("Motion")?;
            keys.push(Key::linear(pos, scale));
        }
    }
    Ok(keys)
}
