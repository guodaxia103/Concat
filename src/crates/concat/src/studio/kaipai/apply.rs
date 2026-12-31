// SPDX-License-Identifier: AGPL-3.0-or-later
//! Resolve newly minted ids on a private copy. Only a complete batch reaches
//! the session, so failed overlays leave no lanes or files in the project.
use super::*;
use concat_doc::commands::made;
const FAILED: &str = "kaipai.syncError";
type Result<T> = std::result::Result<T, &'static str>;

fn font_command(doc: &Doc, part: &Part) -> Result<Option<Command>> {
    let Some((family, path)) = &part.font else {
        return Ok(None);
    };
    let font = model::Font {
        family: family.clone(),
        path: path.clone(),
    };
    let file = concat_host::kaipai::pack::font_source(&font, &doc.fonts).ok_or("kaipai.missing")?;
    Ok(
        (!doc.fonts.iter().any(|f| Path::new(&f.path) == file)).then(|| Command::AddFont {
            family: family.clone(),
            path: file.to_string_lossy().into_owned(),
        }),
    )
}

struct Batch {
    doc: Document<Doc>,
    actions: Vec<Command>,
    selection: Vec<String>,
}
impl Batch {
    fn push(&mut self, command: Command) -> Result<Option<AnyId>> {
        let (next, applied) = made(&self.doc, &command).map_err(|_| FAILED)?;
        self.doc = next;
        self.actions.push(command);
        Ok(applied.created)
    }

    fn font(&mut self, part: &Part) -> Result<()> {
        if let Some(command) = font_command(&self.doc, part)? {
            self.push(command)?;
        }
        Ok(())
    }

    fn insert(&mut self, part: &Part, start: Tick, track: &mut Option<LaneId>) -> Result<()> {
        self.font(part)?;
        let mut source = part.item.clone();
        let len = Some(source.len);
        let cmd = match &mut source.content {
            Content::Title(title) => Command::AddTextClip {
                start,
                len,
                title: Some(title.clone()),
                lane: None,
                above: true,
                offset_y: None,
            },
            Content::Shape(style) => Command::AddShapeClip {
                start,
                len,
                style: Some(style.clone()),
                name: source.name.clone(),
                lane: None,
                above: true,
            },
            Content::Media(cut) => {
                let file = part.media.as_ref().ok_or(FAILED)?;
                if !Path::new(&file.path).is_file() {
                    return Err("kaipai.missing");
                }
                cut.media = if let Some((id, _)) = doc_view::media_at_path(&self.doc, &file.path) {
                    id
                } else {
                    self.push(Command::AddMedia {
                        media: file.clone(),
                    })?
                    .and_then(|v| v.typed())
                    .ok_or(FAILED)?
                };
                let lane = if let Some(lane) = *track {
                    lane
                } else {
                    let lane = self
                        .push(Command::AddTrack { bottom: false })?
                        .and_then(|v| v.typed())
                        .ok_or(FAILED)?;
                    *track = Some(lane);
                    lane
                };
                Command::AddClip {
                    media: cut.media,
                    lane,
                    start,
                    ripple: false,
                }
            }
            _ => return Err(FAILED),
        };
        let id = self
            .push(cmd)?
            .and_then(|v| v.typed::<ItemId>())
            .ok_or(FAILED)?;
        let edits = if matches!(source.content, Content::Media(_)) {
            let lane = doc_view::item(&self.doc, id).ok_or(FAILED)?.lane;
            menus::shape_copy(&self.doc, &source, id, lane, start)
        } else {
            menus::match_commands(&source, id, Tick::ZERO - source.offset)
        };
        self.push(Command::Batch { commands: edits })?;
        self.selection.push(id.to_string());
        Ok(())
    }

    fn style(&mut self, group: &str, id: ItemId, part: &Part) -> Result<()> {
        self.font(part)?;
        let target = doc_view::item(&self.doc, id).ok_or(FAILED)?;
        let current = doc_view::title(target).ok_or(FAILED)?;
        let preset = doc_view::title(&part.item).ok_or(FAILED)?;
        let mut title = match group {
            "font" => Title {
                font_family: preset.font_family.clone(),
                ..current.clone()
            },
            "motion" => Title {
                word_looks: preset.word_looks.clone(),
                ..current.clone()
            },
            _ => Title {
                content: current.content.clone(),
                words: current.words.clone(),
                runs: current.runs.clone(),
                ..preset.clone()
            },
        };
        if title.words.is_empty() {
            title.word_looks = None;
        }
        let mut commands = vec![Command::UpdateClip {
            item: id,
            patch: ItemPatch {
                title: Some(title),
                ..Default::default()
            },
        }];
        if group != "font" {
            for property in doc_view::KEY_PROPERTIES {
                let channel = doc_view::animated(&part.item, property);
                // Do not replace a user's transform keys when changing a
                // typeface or look. The Motion shelf explicitly sets keys.
                if channel.keys.is_empty()
                    || (group != "motion" && doc_view::animated(target, property).is_keyed())
                {
                    continue;
                }
                commands.push(Command::ClearClipKeys { item: id, property });
                let ratio = doc_view::len_s(target) / doc_view::len_s(&part.item);
                for key in &channel.keys {
                    let delta = doc_view::dur_secs(key.at - part.item.offset) * ratio;
                    let value = match property {
                        KeyProperty::OffsetX | KeyProperty::OffsetY | KeyProperty::Rotation => {
                            doc_view::animated(target, property).value + key.value - channel.value
                        }
                        _ => {
                            key.value * doc_view::animated(target, property).value
                                / channel.value.max(0.001)
                        }
                    };
                    commands.push(Command::SetClipKey {
                        item: id,
                        property,
                        at: target.offset + doc_view::dur(delta),
                        value,
                        ease: key.ease.clone(),
                    });
                }
            }
        }
        self.push(Command::Batch { commands })?;
        self.selection.push(id.to_string());
        Ok(())
    }

    fn camera(&mut self, selected: Option<ItemId>, small: bool, at: Tick) -> Result<()> {
        let (id, item) = selected
            .and_then(|id| doc_view::item(&self.doc, id).map(|item| (id, item)))
            .filter(|(_, item)| {
                matches!(doc_view::kind(&self.doc, item), Kind::Video | Kind::Image)
            })
            .ok_or("kaipai.videoHint")?;
        let offset = if at > item.start && Some(at) < item.end() {
            at - item.start
        } else {
            TickDur::ZERO
        };
        let span = doc_view::dur_secs(item.len.dur() - offset).min(3.);
        if span < 0.12 {
            return Err(FAILED);
        }
        let mut commands = vec![];
        for (phase, amount) in [
            (0., 0.),
            (0.15, if small { 1. } else { 0.2 }),
            (0.85, 1.),
            (1., 0.),
        ] {
            for property in [KeyProperty::Scale, KeyProperty::OffsetY] {
                if !small && property == KeyProperty::OffsetY {
                    continue;
                }
                let channel = doc_view::animated(item, property);
                let pos = item.offset + offset + doc_view::dur(phase * span);
                let base = doc_view::value_at(channel, pos);
                let value = if property == KeyProperty::Scale {
                    base * (1. - amount * if small { 0.78 } else { 0.15 })
                } else {
                    base + amount * 0.255
                };
                commands.push(Command::SetClipKey {
                    item: id,
                    property,
                    at: pos,
                    value,
                    ease: Default::default(),
                });
            }
        }
        self.push(Command::Batch { commands })?;
        self.selection.push(id.to_string());
        Ok(())
    }
}

/// A look is deliberately applied to the existing caption lanes in place.
/// Reuse each lane's original baseline so hand-positioned items stay put.
pub(super) fn dress(doc: &Doc, asset: &Asset, locked: impl Fn(LaneId) -> bool) -> Result<Command> {
    let Action::Layers(parts) = &asset.action else {
        return Err(FAILED);
    };
    dress_with(doc, parts.first().ok_or(FAILED)?, locked)
}

pub(super) fn dress_with(
    doc: &Doc,
    first: &Part,
    locked: impl Fn(LaneId) -> bool,
) -> Result<Command> {
    let title = doc_view::title(&first.item).ok_or(FAILED)?;
    let mut commands = vec![];
    if let Some(command) = font_command(doc, first)? {
        commands.push(command);
    }
    let fitted = concat_host::kaipai::pack::fitted_captions(doc, title);
    let mut changed = false;
    for lane in doc_view::lanes(doc) {
        if locked(lane) {
            continue;
        }
        let Some(current) = doc_view::lane(doc, lane).and_then(|l| l.captions.as_ref()) else {
            continue;
        };
        if !fitted.iter().any(|(_, track, _)| *track == lane) {
            continue;
        }
        commands.push(Command::SetCaptionLook {
            lane,
            look: Some(model::CaptionLook::of(title, current.offset_y)),
        });
        changed = true;
    }
    if !changed {
        return Err("kaipai.needCaptions");
    }
    // Keep the lane preset for future captions, then size current items
    // individually. Both changes belong to the same undo step.
    for (item, lane, title) in fitted {
        if !locked(lane) {
            commands.push(Command::UpdateClip {
                item,
                patch: ItemPatch {
                    title: Some(title),
                    ..Default::default()
                },
            });
        }
    }
    Ok(Command::Batch { commands })
}

pub(super) fn plan(
    doc: &Document<Doc>,
    asset: &Asset,
    at: Tick,
    selected: Option<ItemId>,
) -> Result<(Command, Vec<String>)> {
    let mut batch = Batch {
        doc: doc.clone(),
        actions: vec![],
        selection: vec![],
    };
    match &asset.action {
        Action::Camera(small) => batch.camera(selected, *small, at)?,
        Action::Layers(parts) => {
            let first = parts.first().ok_or(FAILED)?;
            if matches!(asset.group, "font" | "text" | "motion" | "caption")
                && let Some(id) = selected
                    .filter(|id| doc_view::item(doc, *id).and_then(doc_view::title).is_some())
            {
                batch.style(asset.group, id, first)?;
            } else {
                let mut track = None;
                for part in parts {
                    let when = if asset.group == "sticker" {
                        at + (part.item.start - first.item.start)
                    } else {
                        at
                    };
                    batch.insert(part, when, &mut track)?;
                }
            }
        }
        _ => return Err(FAILED),
    }
    Ok((
        Command::Batch {
            commands: batch.actions,
        },
        batch.selection,
    ))
}
