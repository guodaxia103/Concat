// SPDX-License-Identifier: AGPL-3.0-or-later
//! Offline evidence for a template switch. No arbitrary paths in this schema.
//! Imported timelines take priority. Inferred versions use a compatible
//! composition and editable presets from the native material index.
use super::*;

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
/// Local template inventory row, including optional switch observations.
pub struct Profile {
    /// Stable SEC identifier.
    pub code: String,
    /// Display name.
    pub name: String,
    /// Observed STM anchors.
    pub roles: Vec<Role>,
    /// Text package ids by frequency.
    pub candidate: Vec<String>,
    /// Observed behind-subject count.
    pub behind: usize,
    /// Count from a timeline snapshot. None means unobserved.
    pub scenes: Option<usize>,
    /// Explicitly highlighted ranges in a snapshot.
    pub highlights: Option<usize>,
    /// Local scene package identifiers.
    pub effects: Vec<String>,
    /// Sound cue start and duration in milliseconds.
    pub beats: Vec<[i64; 2]>,
    /// A completed switch was observed.
    pub stored: bool,
    /// Local poster filename.
    pub cover: String,
}
#[derive(Debug, Deserialize, Default)]
#[serde(default)]
pub struct Role {
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
    pub count: usize,
}

#[derive(Debug, Default)]
/// Text samples and matching installed font references.
pub struct Palette {
    /// Editable text styles.
    pub looks: Vec<Title>,
    /// Fonts for these styles.
    pub fonts: Vec<Font>,
}

impl Profile {
    pub(super) fn primary(&self) -> Option<&Role> {
        self.roles
            .iter()
            .filter(|r| (0.05..=0.95).contains(&r.y) && (0.05..=0.95).contains(&r.x))
            .max_by_key(|r| r.count)
    }
    pub(super) fn layout(&self) -> usize {
        if self.scenes == Some(0) {
            return 4;
        }
        if self.name.contains("双语") {
            return 5;
        }
        if self.behind > 0 {
            return if self.behind <= 2 { 1 } else { 0 };
        }
        if self.primary().is_some_and(|r| (r.x - 0.5).abs() > 0.14)
            || self.effects.iter().any(|s| s == "604049527")
        {
            return 3;
        }
        if self.name.contains("画中画") || self.effects.iter().any(|s| s == "613063572") {
            return 2;
        }
        if self.scenes.is_some() && self.behind == 0 {
            // Prefer a reference without foreground cutouts.
            return if self.effects.iter().any(|s| s == "604083079") {
                2
            } else {
                4
            };
        }
        if self.beats.len() >= 6 {
            return if self.roles.len() > 1 || self.name.contains("综艺") {
                1
            } else {
                0
            };
        }
        if !self.effects.is_empty() || self.roles.iter().any(|r| r.count > 40) {
            return 0;
        }
        4
    }
    fn accent(&self, palette: &Palette) -> Color {
        for (keyword, rgb) in [
            ("粉", 0xff99ce),
            ("紫", 0xd5adff),
            ("橙", 0xffad42),
            ("红", 0xff535b),
            ("绿", 0x68ef9c),
            ("蓝", 0x6fcaff),
            ("金", 0xffda80),
            ("黄", 0xffed58),
            ("棕", 0xf3b98c),
            ("元气卡通", 0xffca36),
            ("多色", 0xff85a6),
            ("城市", 0xff7739),
            ("简约ins", 0xf6ecd9),
        ] {
            if self.name.contains(keyword) {
                return Color::rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8);
            }
        }
        palette
            .looks
            .iter()
            .map(|l| l.color)
            .find(|c| {
                c.r.max(c.g).max(c.b) > 120 && c.r.max(c.g).max(c.b) - c.r.min(c.g).min(c.b) > 40
            })
            .unwrap_or(Color::rgb(255, 225, 90))
    }
}

pub(super) fn family(style: usize) -> usize {
    match style {
        1 | 5 => 1,
        2 | 3 => 2,
        _ => 0,
    }
}

// Keep a numeral together with its unit when the reference supplied a
// plain, two-part heading. Do not invalidate word timings or style ranges.
fn heading_lines(recipe: &Recipe) -> BTreeMap<ItemId, String> {
    let mut lines: Vec<_> = rows(&recipe.doc, recipe.seq)
        .filter_map(|(id, item)| {
            let Content::Title(t) = &item.content else {
                return None;
            };
            (recipe
                .roles
                .get(&id.to_string())
                .is_some_and(|k| k == "title")
                && t.words.is_empty()
                && t.runs.is_empty())
            .then_some((id, item, t.content.as_str()))
        })
        .collect();
    lines.sort_by(|a, b| {
        a.1.picture
            .offset_y
            .value
            .total_cmp(&b.1.picture.offset_y.value)
    });
    let [(a, first, upper), (b, second, lower)] = lines.as_slice() else {
        return BTreeMap::new();
    };
    let rest = upper.trim_end_matches(|c: char| c.is_ascii_digit());
    if first.start != second.start
        || first.len != second.len
        || rest.is_empty()
        || rest.len() == upper.len()
        || !["分钟", "小时", "秒", "天", "步"]
            .iter()
            .any(|unit| lower.starts_with(unit))
    {
        return BTreeMap::new();
    }
    BTreeMap::from([
        (*a, rest.to_owned()),
        (*b, format!("{}{lower}", &upper[rest.len()..])),
    ])
}

pub(super) fn customize(
    root: &Path,
    recipe: &mut Recipe,
    profile: &Profile,
    palette: &Palette,
) -> Result<()> {
    let headings = heading_lines(recipe);
    let mut edit = recipe.doc.begin("Template style", Origin(0));
    let accent = profile.accent(palette);
    recipe.accent = Some(accent);
    for f in &palette.fonts {
        if !edit.fonts.iter().any(|old| old.family == f.family) {
            edit.fonts.push(f.clone());
        }
    }
    let seq = recipe.seq;
    let frame = &recipe.doc.sequences.get(seq).ok_or("Frame")?.frame;
    let aspect = f64::from(frame.width.get()) / f64::from(frame.height.get());
    let role = |id: ItemId| recipe.roles.get(&id.to_string()).map(String::as_str);
    let mut cues: Vec<_> = rows(&recipe.doc, seq)
        .filter(|(id, _)| role(*id) == Some("caption"))
        .collect();
    cues.sort_by_key(|(_, i)| i.start);
    recipe.scenes = profile.scenes;
    recipe.highlights = profile.highlights;
    recipe.anchors = placement::Anchors::observed(profile);
    let positions = placement::positions(&cues, recipe.anchors, aspect);
    let mut poses: BTreeMap<_, _> = positions.into_iter().collect();
    for (id, src) in rows(&recipe.doc, seq) {
        let Content::Title(original) = &src.content else {
            continue;
        };
        let is_caption = role(id) == Some("caption");
        let headline = matches!(role(id), Some("title" | "label" | "emphasis"));
        if !is_caption && !headline {
            continue;
        }
        let emphasis = original.runs.iter().any(|r| r.color.is_some());
        let n = if headline {
            1
        } else if emphasis {
            2
        } else {
            0
        };
        let preset = palette.looks.get(n).or(palette.looks.first());
        let mut out = preset.unwrap_or(original).clone();
        out.content = headings.get(&id).unwrap_or(&original.content).clone();
        out.words = original.words.clone();
        out.runs = original.runs.clone();
        out.word_looks = None;
        let zoom = poses.get(&id).map_or(1., |p| p.zoom);
        out.font_size = original.font_size * zoom;
        // A poster may be light-on-light or dark-on-dark on the actual take.
        // Independent of the canvas resolution, reserve an outline in ems.
        if out.plate.is_none() {
            let c = out.color;
            let light =
                (u32::from(c.r) * 299 + u32::from(c.g) * 587 + u32::from(c.b) * 114) > 135000;
            out.stroke_color = if light { Color::BLACK } else { Color::WHITE };
            out.stroke_width = out.stroke_width.max(out.font_size * 0.058);
            out.shadow = true;
        }
        if is_caption && preset.is_none() {
            out.color = Color::WHITE;
            out.stroke_color = Color::BLACK;
            out.stroke_width = out.stroke_width.max(0.003);
        }
        let ink = if out.color == accent {
            Color::WHITE
        } else {
            accent
        };
        for run in &mut out.runs {
            if run.color.is_some() {
                run.color = Some(ink);
            }
        }
        if is_caption {
            if profile.highlights == Some(0) {
                for run in &mut out.runs {
                    run.color = None;
                }
            } else {
                adaptive::highlight(&mut out, ink);
            }
        } else if preset.is_none()
            || (palette.looks.len() == 1 && accent != out.color && out.color == Color::WHITE)
        {
            out.color = accent;
        }
        let (pose, height) = poses
            .remove(&id)
            .map_or_else(|| (src.clone(), 0.16), |p| (p.item, p.height));
        adaptive::fit_caption(&mut out, aspect, &pose, height);
        edit.items.update(id, |i| {
            if headings.contains_key(&id) {
                i.name = out.content.clone();
            }
            i.picture = pose.picture;
            i.content = Content::Title(out);
        })?;
    }
    if profile.layout() == 4
        && let Some(count) = profile.scenes.filter(|&c| c > 0)
    {
        // Only the number of scenes survives. Prefer logged accent times
        // on the demo take, then spaced caption onsets. No borrowed mattes.
        let mut starts = Vec::new();
        let events = profile
            .beats
            .iter()
            .filter_map(|&[ms, _]| {
                if !(0..=86400000).contains(&ms) {
                    return None;
                }
                Some(Tick::ZERO + TickDur::from_millis(ms)?)
            })
            .chain(cues.iter().map(|(_, i)| i.start));
        for at in events {
            if starts.len() >= count.min(16) {
                break;
            }
            if at.display_seconds() < 1.
                || starts
                    .iter()
                    .any(|t: &Tick| (t.display_seconds() - at.display_seconds()).abs() < 3.)
            {
                continue;
            }
            starts.push(at);
        }
        starts.sort();
        for (id, i) in rows(&recipe.doc, seq).filter(|(id, _)| role(*id) == Some("video")) {
            if i.picture.scale.is_keyed() || i.picture.scale.value != 1. {
                continue;
            }
            let keys = adaptive::camera(i, starts.iter().copied(), 1.09)?;
            edit.items.update(id, |v| v.picture.scale.keys = keys)?;
        }
    }
    align_sounds(root, &mut edit, recipe, profile)?;
    recipe.doc = edit.commit()?.into_document();
    Ok(())
}

// Short sounds are anchored to logged events on the demo take only. Durations
// identify plausible substitutes, not the identity of the original sound.
fn align_sounds(
    root: &Path,
    edit: &mut Draft<Model>,
    recipe: &mut Recipe,
    p: &Profile,
) -> Result<()> {
    let mut sounds = vec![];
    let mut end = Tick::ZERO;
    for (id, src) in rows(&recipe.doc, recipe.seq) {
        match recipe.roles.get(&id.to_string()).map(String::as_str) {
            Some("audio") if src.len.dur().display_seconds() < 10. && src.link.is_none() => {
                sounds.push(src.clone());
                edit.items.remove(id)?;
            }
            Some("video") => end = end.max(src.end().ok_or("Invalid picture length")?),
            _ => {}
        }
    }
    if p.beats.is_empty() {
        return Ok(());
    }
    // Additional local effects can be matched even for a layout with no stings.
    for style in [1, 5, 0] {
        if style == p.layout() {
            continue;
        }
        let other = Recipe::load(root, style);
        let Ok(other) = other else { continue };
        for (id, src) in rows(&other.doc, other.seq) {
            if other
                .roles
                .get(&id.to_string())
                .is_none_or(|v| v != "audio")
                || src.len.dur().display_seconds() >= 10.
            {
                continue;
            }
            let Content::Media(cut) = &src.content else {
                continue;
            };
            let Some(m) = other.doc.media.get(cut.media) else {
                continue;
            };
            if m.kind != MediaKind::Audio {
                continue;
            }
            let Ok(mid) = asset(edit, m) else { continue };
            let mut item = Item::new(
                src.lane,
                Tick::ZERO,
                src.len,
                Content::Media(MediaCut::whole(mid)),
            );
            item.name = src.name.clone();
            item.sound = src.sound.clone();
            sounds.push(item);
        }
    }
    let mut tracks: Vec<(LaneId, Tick)> = vec![];
    let mut beats = p.beats.clone();
    beats.sort();
    beats.dedup();
    for [at, duration] in beats.into_iter().take(128) {
        if !(0..=86400000).contains(&at) || !(1..=10000).contains(&duration) {
            continue;
        }
        let distance = |item: &Item| {
            ((item.len.dur().display_seconds() * 1000.).round() as i64).abs_diff(duration)
        };
        let Some(src) = sounds
            .iter()
            .min_by_key(|i| distance(i))
            .filter(|i| distance(i) <= 40)
        else {
            continue;
        };
        let at = Tick::ZERO + TickDur::from_millis(at).ok_or("Bad cue")?;
        if at >= end {
            continue;
        }
        let len = (end - at)
            .min(TickDur::from_millis(duration).ok_or("Bad length")?)
            .to_len()
            .ok_or("Empty cue")?
            .min(src.len);
        let until = at.checked_add(len).ok_or("Overflow")?;
        let lane = if let Some((id, busy)) = tracks.iter_mut().find(|(_, busy)| *busy <= at) {
            *busy = until;
            *id
        } else {
            let id = adaptive::lane(edit, recipe.seq, false)?;
            tracks.push((id, until));
            id
        };
        let mut next = Item::new(lane, at, len, src.content.clone());
        next.sound.volume.value = src.sound.volume.value.min(0.65);
        next.name = src.name.clone();
        let id = edit.mint()?;
        edit.items.insert(id, next)?;
        recipe.roles.insert(id.to_string(), "audio".into());
    }
    Ok(())
}
