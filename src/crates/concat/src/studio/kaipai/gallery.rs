// SPDX-License-Identifier: AGPL-3.0-or-later
//! Poster data stays independent of the (considerably slower) material scan.
use super::*;
use crate::ui::KpPoster;
use concat_host::kaipai::{
    archive,
    pack::{self, Plan, STYLES},
};
use slint::Model as _;
use std::fs;

#[derive(serde::Deserialize)]
pub(super) struct Row {
    pub code: String,
    pub name: String,
    #[serde(default)]
    pub candidate: Vec<String>,
    #[serde(default)]
    cover: String,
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
            && r.code.len() <= 15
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
                code: id.into(),
                name: name.into(),
                cover: String::new(),
                candidate: Vec::new(),
            });
        }
    }
    let root = archive().map(|dir| dir.join("covers"));
    let fav = favorites();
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
    items.sort_by_key(|(_, im, s)| (s.unwrap_or(4), im.is_none()));
    let _ = weak.upgrade_in_event_loop(move |app| {
        let ui = app.global::<KaiPai>();
        let posters = items
            .into_iter()
            .map(|(r, im, s)| KpPoster {
                favorite: fav.contains(&r.code),
                name: r.name.into(),
                code: r.code.into(),
                key: s.map_or(-5, |i| -2 - i as i32),
                original: im.is_some(),
                has_image: im.is_some(),
                cover: im.as_ref().map(image_of).unwrap_or_default(),
                ..Default::default()
            })
            .collect::<Vec<_>>();
        ui.set_posters(ModelRc::new(VecModel::from(posters)));
    });
}

pub(super) fn link(app: &App, assets: &[Asset]) {
    let ui = app.global::<KaiPai>();
    let mut posters = ui.get_posters().iter().collect::<Vec<_>>();
    for p in &mut posters {
        if (-4..=-2).contains(&p.key) {
            continue;
        }
        p.key = -5;
        if let Some((i, a)) = assets.iter().enumerate().find(|(_, a)| {
            a.group == "dress" && (a.name == p.name.as_str() || a.detail.ends_with(p.code.as_str()))
        }) {
            p.key = i as i32;
            p.inferred = a.detail.starts_with(&t("kaipai.inferred"));
            if !p.original
                && let Some(im) = &a.image
            {
                p.cover = image_of(im);
                p.has_image = true;
            }
        }
    }
    ui.set_posters(ModelRc::new(VecModel::from(posters)));
}
pub(super) fn connect(app: &App) {
    let ui = app.global::<KaiPai>();
    ui.on_filter(|items, q, tab| {
        let q = q.trim().to_lowercase();
        let found = items
            .iter()
            .filter(|p| {
                let keep = match tab {
                    1 => p.favorite,
                    2 => (-4..=-2).contains(&p.key),
                    3 => p.key >= 0,
                    _ => true,
                };
                keep && (q.is_empty()
                    || p.name.to_lowercase().contains(&q)
                    || p.code.to_lowercase().contains(&q))
            })
            .collect::<Vec<_>>();
        ModelRc::new(VecModel::from(found))
    });
    let weak = app.as_weak();
    ui.on_mark(move |code| {
        let Some(app) = weak.upgrade() else { return };
        let ui = app.global::<KaiPai>();
        let mut posters = ui.get_posters().iter().collect::<Vec<_>>();
        for p in &mut posters {
            if p.code == code {
                p.favorite = !p.favorite;
            }
        }
        let ids = posters
            .iter()
            .filter(|p| p.favorite)
            .map(|p| p.code.to_string())
            .collect::<Vec<_>>();
        if let Some(path) = favorite_path()
            && let Some(parent) = path.parent()
        {
            let _ = fs::create_dir_all(parent);
            if let Ok(bytes) = serde_json::to_vec(&ids) {
                let _ = fs::write(path, bytes);
            }
        }
        ui.set_posters(ModelRc::new(VecModel::from(posters)));
    });
}
pub(super) fn pack(studio: &mut Studio, key: i32) {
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
    let result = pack::plan(
        &studio.document,
        &root.join("Concat"),
        if key == -1 {
            None
        } else {
            Some((-key - 2) as usize)
        },
        &locked,
    );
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
                studio.notify(&t("kaipai.packFail"), true);
                return;
            }
            studio.echo = None;
            studio.refresh_document();
            studio.selection.clear();
            studio.after_change();
            studio.notify(
                &t(if missing > 0 {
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
            studio.notify(&t("kaipai.cues"), false);
        }
        Err(e) => {
            log::warn!("pack unavailable: {e}");
            studio.notify(&t("kaipai.packFail"), true);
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
        studio.notify(&t("kaipai.needCaptions"), true);
        return;
    };
    let Ok(command) = apply::dress(draft.tables(), asset, |lane| studio.lane_locked(lane)) else {
        studio.notify(&t("kaipai.needCaptions"), true);
        return;
    };
    if concat_doc::commands::apply(&mut draft, &command).is_err() {
        studio.notify(&t("kaipai.syncError"), true);
        return;
    }
    let selection = studio.selected_ids();
    let Some(session) = studio.session.as_mut() else {
        return;
    };
    session.set_selection(selection);
    if session.commit_timeline(draft).is_err() {
        studio.notify(&t("kaipai.syncError"), true);
        return;
    }
    studio.echo = None;
    studio.refresh_document();
    studio.selection.clear();
    studio.after_change();
}
