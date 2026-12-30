// SPDX-License-Identifier: AGPL-3.0-or-later
//! Poster data stays independent of the (considerably slower) material scan.
use super::*;
use crate::ui::{Editor, KpPoster};
use concat_host::kaipai::{
    archive,
    pack::{self, Palette, Plan, Profile, STYLES},
};
use slint::Model as _;
use std::fs;

#[derive(serde::Deserialize)]
pub(super) struct Row {
    #[serde(flatten)]
    pub profile: Profile,
    #[serde(default)]
    categories: Vec<String>,
    #[serde(default)]
    hot_rank: Option<usize>,
    #[serde(default)]
    category_ranks: std::collections::HashMap<String, i32>,
}
impl std::ops::Deref for Row {
    type Target = Profile;
    fn deref(&self) -> &Profile {
        &self.profile
    }
}
// The desktop template strip, excluding the cross-library Favorites shelf.
const ORDER: [&str; 18] = [
    "热门",
    "最新",
    "视频日记",
    "AI画中画",
    "Vlog",
    "双语",
    "随心换色",
    "SVIP",
    "亮黄",
    "蓝色",
    "暖橙",
    "赤红",
    "森绿",
    "粉紫",
    "金棕",
    "黑白",
    "彩色",
    "节日",
];

pub(super) fn categories(row: &Row) -> Vec<String> {
    let mut tags: Vec<String> = row
        .categories
        .iter()
        .map(|s| s.trim())
        .filter(|s| {
            !s.is_empty()
                && s.chars().count() <= 24
                && !matches!(*s, "全部" | "收藏" | "我的" | "更多" | "网感模板")
        })
        .take(24)
        .map(str::to_owned)
        .collect();
    if !tags.is_empty() {
        return tags;
    }
    // A name can indicate a colour or format, never membership or recency.
    for (key, terms) in [
        ("双语", &["双语"][..]),
        ("随心换色", &["可换色"][..]),
        ("AI画中画", &["画中画"][..]),
        ("Vlog", &["Vlog", "vlog"][..]),
        ("节日", &["新年", "马年", "祝福"][..]),
        ("亮黄", &["黄"][..]),
        ("蓝色", &["蓝"][..]),
        ("暖橙", &["橙"][..]),
        ("赤红", &["红"][..]),
        ("森绿", &["绿"][..]),
        ("粉紫", &["粉", "紫"][..]),
        ("金棕", &["金", "棕"][..]),
        ("黑白", &["黑", "白"][..]),
        ("彩色", &["彩", "多色", "撞色"][..]),
    ] {
        if terms.iter().any(|part| row.name.contains(part)) {
            tags.push(key.to_owned());
        }
    }
    tags
}

pub(super) fn category_order(tags: &[String]) -> Vec<String> {
    let mut result = ORDER.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    for tag in tags {
        if !result.contains(tag) {
            result.push(tag.clone());
        }
    }
    result
}

pub(super) fn inventory() -> Vec<Row> {
    let Some(dir) = archive() else { return vec![] };
    let path = dir.join("inventory.json");
    let mut rows: Vec<Row> = fs::symlink_metadata(&path)
        .ok()
        .filter(|m| m.is_file() && m.len() < 2_000_000)
        .and_then(|_| fs::read(path).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    rows.truncate(512);
    rows.retain(|r| {
        r.code.starts_with("SEC")
            && r.code.len() == 7
            && r.code[3..].bytes().all(|b| b.is_ascii_digit())
    });
    rows
}

fn favorite_path() -> Option<PathBuf> {
    Some(dirs::data_local_dir()?.join("Concat/kaipai-favorites.json"))
}
fn favorites() -> HashSet<String> {
    favorite_path()
        .and_then(|p| fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}
fn image_of(im: &image::RgbaImage) -> Image {
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
        im.as_raw(),
        im.width(),
        im.height(),
    ))
}
pub(super) fn load(weak: slint::Weak<App>) {
    let mut rows = inventory();
    for &(id, name, _) in &STYLES {
        if !rows.iter().any(|r| r.code == id) {
            rows.push(Row {
                profile: Profile {
                    code: id.into(),
                    name: name.into(),
                    ..Default::default()
                },
                categories: vec![],
                hot_rank: None,
                category_ranks: Default::default(),
            });
        }
    }
    let root = archive().map(|dir| dir.join("covers"));

    let mut items = Vec::new();
    for row in rows {
        let im = root.as_ref().and_then(|dir| {
            let p = dir.join(Path::new(&row.cover).file_name()?);
            if !p.canonicalize().ok()?.starts_with(dir.canonicalize().ok()?) {
                return None;
            }
            index::picture(&p)
        });
        let style = STYLES.iter().position(|s| s.0 == row.code);
        items.push((row, im, style));
    }
    // The observed hot cards lead the discovery page. All local templates
    // remain searchable here, including those without a published name.
    items.sort_by_key(|(row, im, s)| {
        (
            row.hot_rank.unwrap_or(usize::MAX),
            im.is_none(),
            s.unwrap_or(STYLES.len()),
        )
    });
    let _ = weak.upgrade_in_event_loop(move |app| {
        let ui = app.global::<KaiPai>();
        let mut kinds = Vec::new();
        let posters = items
            .into_iter()
            .map(|(r, im, s)| {
                let tags = categories(&r);
                for tag in &tags {
                    if !kinds.contains(tag) {
                        kinds.push(tag.clone());
                    }
                }
                KpPoster {
                    ranks: ModelRc::new(VecModel::from(
                        tags.iter()
                            .map(|tag| r.category_ranks.get(tag).copied().unwrap_or(i32::MAX))
                            .collect::<Vec<_>>(),
                    )),
                    categories: strings(tags),
                    native: Default::default(),
                    key: s.map_or_else(
                        || -1000 - r.code[3..].parse::<i32>().unwrap(),
                        |n| -2 - n as i32,
                    ),
                    name: r.profile.name.into(),
                    code: r.profile.code.into(),
                    has_image: im.is_some(),
                    cover: im.as_ref().map(image_of).unwrap_or_default(),
                    ..Default::default()
                }
            })
            .collect::<Vec<_>>();
        let mut labels = category_order(&kinds);
        labels.retain(|s| kinds.contains(s));
        ui.set_categories(strings(labels));
        ui.set_posters(ModelRc::new(VecModel::from(posters)));
    });
}

// Lookup by material id, never translated name or a position in a filtered list.
pub(super) fn palette(row: &Profile, assets: &[Asset]) -> Palette {
    let mut palette = Palette::default();
    for id in row
        .candidate
        .iter()
        .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
        .take(4)
    {
        let Some(asset) = assets.iter().find(|a| {
            matches!(a.group, "text" | "caption")
                && a.detail.rsplit(" · ").next() == Some(id.as_str())
        }) else {
            continue;
        };
        let Action::Layers(parts) = &asset.action else {
            continue;
        };
        let Some(part) = parts.first() else { continue };
        if let Some(title) = doc_view::title(&part.item) {
            palette.looks.push(title.clone());
            if let Some((family, path)) = &part.font {
                palette.fonts.push(model::Font {
                    family: family.clone(),
                    path: path.clone(),
                });
            }
        }
    }
    palette
}

fn strings(values: impl IntoIterator<Item = String>) -> ModelRc<slint::SharedString> {
    ModelRc::new(VecModel::from(
        values
            .into_iter()
            .map(slint::SharedString::from)
            .collect::<Vec<_>>(),
    ))
}
// A category starts on a new row. The same SEC may occur at different
// positions in several sections, but appears only once in search or favorites.
pub(super) fn layout(
    posters: Vec<KpPoster>,
    labels: &[slint::SharedString],
    columns: i32,
    height: f32,
) -> Vec<KpPoster> {
    let columns = columns.max(1) as usize;
    let mut groups = vec![Vec::new(); labels.len() + 1];
    for poster in posters {
        let mut placed = false;
        for (i, tag) in poster.categories.iter().enumerate() {
            if let Some(idx) = labels.iter().position(|name| name == &tag) {
                let rank = poster.ranks.row_data(i).unwrap_or(i32::MAX);
                groups[idx].push((rank, poster.clone()));
                placed = true;
            }
        }
        if !placed {
            groups[labels.len()].push((0, poster));
        }
    }
    let mut cards = Vec::new();
    let mut y = 0.0;
    for (section, mut group) in groups.into_iter().enumerate() {
        if group.is_empty() {
            continue;
        }
        group.sort_by_key(|p| p.0);
        if !cards.is_empty() {
            y += 20.0;
        }
        let rows = group.len().div_ceil(columns);
        for (i, (_, mut card)) in group.into_iter().enumerate() {
            card.section = section as i32;
            card.column = (i % columns) as i32;
            card.top = y + (i / columns) as f32 * height;
            cards.push(card);
        }
        y += rows as f32 * height;
    }
    cards
}

pub(super) fn connect(app: &App) {
    let ui = app.global::<KaiPai>();
    ui.set_saved(strings(favorites()));
    ui.on_starred(|ids, code| ids.iter().any(|id| id == code));
    let weak = app.as_weak();
    ui.on_offsets(|cards, count| {
        let mut offsets = vec![0.0; count.max(0) as usize];
        let mut last = None;
        for card in cards.iter() {
            if last != Some(card.section) {
                if let Some(y) = offsets.get_mut(card.section as usize) {
                    *y = card.top;
                } else if card.section == count && card.top > 0.0 {
                    offsets.push(card.top);
                }
                last = Some(card.section);
            }
        }
        ModelRc::new(VecModel::from(offsets))
    });
    ui.on_active(|stops, y| {
        stops
            .iter()
            .enumerate()
            .filter(|(_, top)| *top > 0.0 && *top <= y + 0.5)
            .map(|(i, _)| i as i32)
            .last()
            .unwrap_or(0)
    });
    ui.on_filter(
        move |items, q, categories, only, native, ids, columns, height| {
            let q = q.trim().to_lowercase();
            let mut found = Vec::new();
            if (only || native)
                && let Some(app) = weak.upgrade()
            {
                for native in app.global::<Editor>().get_templates().iter() {
                    let code = format!("concat:{}", native.path);
                    if (!only || ids.iter().any(|id| id.as_str() == code))
                        && native.name.to_lowercase().contains(&q)
                    {
                        found.push(KpPoster {
                            code: code.into(),
                            native: native.path,
                            name: native.name,
                            ..Default::default()
                        });
                    }
                }
            }
            found.extend(items.iter().filter(|p| {
                let keep = !native && (!only || ids.iter().any(|id| id == p.code));
                keep && (q.is_empty()
                    || p.name.to_lowercase().contains(&q)
                    || p.code.to_lowercase().contains(&q))
            }));
            let labels = if only || native || !q.is_empty() {
                Vec::new()
            } else {
                categories.iter().collect()
            };
            ModelRc::new(VecModel::from(layout(found, &labels, columns, height)))
        },
    );
    let weak = app.as_weak();
    ui.on_mark(move |code| {
        let Some(app) = weak.upgrade() else { return };
        let ui = app.global::<KaiPai>();
        let mut ids = favorites();
        if !ids.remove(code.as_str()) {
            ids.insert(code.to_string());
        }
        if let Some(path) = favorite_path()
            && let Some(parent) = path.parent()
            && fs::create_dir_all(parent).is_ok()
            && let Ok(bytes) = serde_json::to_vec(&ids)
            && fs::write(&path, bytes).is_ok()
        {
            ui.set_saved(strings(ids));
        } else {
            log::warn!("Failed to save template favorites");
        }
    });
}
pub(super) fn pack(studio: &mut Studio, key: i32, assets: &Assets) {
    let Some(root) = dirs::video_dir() else {
        return;
    };
    studio.flush_commit();
    let locked = studio
        .document
        .lanes
        .ids()
        .filter(|id| studio.lane_locked(*id))
        .collect();
    let now = std::time::Instant::now();
    let root = root.join("Concat");
    let result = if (-10999..=-1000).contains(&key) {
        let code = format!("SEC{:04}", -key - 1000);
        let Some(row) = inventory().into_iter().find(|p| p.code == code) else {
            studio.notify(&asset_text("kaipai.packFail"), true);
            return;
        };
        let presets = palette(&row, &assets.lock().unwrap());
        if !row.candidate.is_empty() && presets.looks.is_empty() {
            studio.notify(&asset_text("kaipai.presetsMissing"), true);
            return;
        }
        pack::plan_profile(&studio.document, &root, &row, &presets, &locked)
    } else {
        let style = key.checked_neg().and_then(|v| usize::try_from(v - 2).ok());
        pack::plan(&studio.document, &root, style, &locked)
    };
    match result {
        Ok(Plan::Select(sequence)) => {
            if studio.document.view.showing != Some(sequence) {
                studio.selection.clear();
                studio.apply(Command::SelectTimeline { sequence });
            }
        }
        Ok(Plan::Create(draft, exact, missing)) => {
            let selection = studio.selected_ids();
            let Some(session) = studio.session.as_mut() else {
                return;
            };
            session.set_selection(selection);
            if let Err(e) = session.commit_timeline(*draft) {
                log::warn!("pack commit failed: {e}");
                studio.notify(&asset_text("kaipai.packFail"), true);
                return;
            }
            studio.echo = None;
            studio.refresh_document();
            studio.selection.clear();
            studio.after_change();
            studio.notify(
                &asset_text(if missing > 0 {
                    "kaipai.partial"
                } else if exact {
                    "kaipai.packed"
                } else {
                    "kaipai.adapted"
                }),
                false,
            );
        }
        Ok(Plan::Captions) => {
            studio.handle(crate::Msg::Captions(crate::CaptionsMsg::Open));
            studio.notify(&asset_text("kaipai.cues"), false);
        }
        Err(e) => {
            log::warn!("pack unavailable: {e}");
            studio.notify(&asset_text("kaipai.packFail"), true);
        }
    }
    log::debug!("KaiPai planning and timeline switch: {:?}", now.elapsed());
}

pub(super) fn first_look(studio: &mut Studio, asset: &Asset) {
    let Some(root) = dirs::video_dir() else {
        return;
    };
    let locked = studio
        .document
        .lanes
        .ids()
        .filter(|id| studio.lane_locked(*id))
        .collect();
    let Ok(mut draft) = pack::caption_version(&studio.document, &root.join("Concat"), &locked)
    else {
        studio.notify(&asset_text("kaipai.needCaptions"), true);
        return;
    };
    let Ok(command) = apply::dress(draft.tables(), asset, |lane| studio.lane_locked(lane)) else {
        studio.notify(&asset_text("kaipai.needCaptions"), true);
        return;
    };
    if concat_doc::commands::apply(&mut draft, &command).is_err() {
        studio.notify(&asset_text("kaipai.syncError"), true);
        return;
    }
    let selection = studio.selected_ids();
    let Some(session) = studio.session.as_mut() else {
        return;
    };
    session.set_selection(selection);
    if session.commit_timeline(draft).is_err() {
        studio.notify(&asset_text("kaipai.syncError"), true);
        return;
    }
    studio.echo = None;
    studio.refresh_document();
    studio.selection.clear();
    studio.after_change();
}
