// SPDX-License-Identifier: AGPL-3.0-or-later
//! Per-window, lazy local material library. No editor state crosses to the scanner.
use super::*;
use crate::ui::{App, KaiPai, KpCard, KpPage, KpSection};
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};
mod apply;
mod gallery;
mod index;
mod locale;
use locale::t;
#[cfg(test)]
mod tests;

#[derive(Clone)]
struct Part {
    item: Item,
    media: Option<model::Media>,
    font: Option<(String, String)>,
}
enum Action {
    Layers(Vec<Part>),
    Audio(PathBuf),
    Camera(bool),
    Push,
    Cover,
}
struct Asset {
    group: &'static str,
    name: String,
    detail: String,
    action: Action,
    image: Option<image::RgbaImage>,
}

type Assets = Arc<Mutex<Vec<Asset>>>;
pub(crate) struct Shelf(Assets);

fn poses(asset: &Asset) -> ModelRc<crate::ui::MotionPose> {
    let Action::Layers(parts) = &asset.action else {
        return ModelRc::default();
    };
    if !matches!(asset.group, "caption" | "motion" | "text") {
        return ModelRc::default();
    }
    let item = &parts[0].item;
    let pic = &item.picture;
    if !doc_view::KEY_PROPERTIES
        .into_iter()
        .any(|k| doc_view::animated(item, k).is_keyed())
    {
        return ModelRc::default();
    }
    let frames = (0..60)
        .map(|i| {
            let time = item.offset + doc_view::dur(doc_view::len_s(item) * f64::from(i) / 60.);
            crate::ui::MotionPose {
                dx: (doc_view::value_at(&pic.offset_x, time) - pic.offset_x.value) as f32,
                dy: (doc_view::value_at(&pic.offset_y, time) - pic.offset_y.value) as f32,
                rotation: doc_view::value_at(&pic.rotation, time) as f32,
                opacity: doc_view::value_at(&pic.opacity, time) as f32,
                scale: doc_view::value_at(&pic.scale, time) as f32,
                sx: doc_view::value_at(&pic.stretch_x, time) as f32,
                sy: doc_view::value_at(&pic.stretch_y, time) as f32,
            }
        })
        .collect::<Vec<_>>();
    ModelRc::new(VecModel::from(frames))
}

fn pages(assets: &[Asset]) -> ModelRc<KpPage> {
    let mut pages = vec![KpPage::default(); 10];
    for (page, groups) in [
        (1, &["text", "font", "motion"][..]),
        (2, &["sticker"][..]),
        (3, &["cut"][..]),
        (4, &["effect"][..]),
        (6, &["dress", "template", "cover"][..]),
        (8, &["audio"][..]),
        (9, &["caption"][..]),
    ] {
        let mut sections = vec![];
        for &group in groups {
            let mut cards = vec![];
            for (key, asset) in assets.iter().enumerate().filter(|(_, a)| a.group == group) {
                let cover = asset.image.as_ref().map(|im| {
                    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                        im.as_raw(),
                        im.width(),
                        im.height(),
                    ))
                });
                cards.push(KpCard {
                    frames: poses(asset),
                    key: key as i32,
                    name: asset.name.as_str().into(),
                    detail: asset.detail.as_str().into(),
                    enabled: !matches!(asset.action, Action::Cover),
                    has_image: cover.is_some(),
                    cover: cover.unwrap_or_default(),
                });
            }
            if !cards.is_empty() {
                sections.push(KpSection {
                    kind: group.into(),
                    label: t(&format!("kaipai.{group}")).into(),
                    cards: ModelRc::new(VecModel::from(cards)),
                });
            }
        }
        pages[page].sections = ModelRc::new(VecModel::from(sections));
    }
    ModelRc::new(VecModel::from(pages))
}

pub(crate) fn connect(app: &App) -> Shelf {
    app.global::<KaiPai>()
        .on_translate(|lang, key| locale::translate(lang.as_str(), key.as_str()).into());
    gallery::connect(app);
    let assets = Assets::default();
    let store = assets.clone();
    let weak = app.as_weak();
    app.global::<KaiPai>().on_sync(move || {
        let Some(app) = weak.upgrade() else { return };
        let ui = app.global::<KaiPai>();
        if ui.get_busy() {
            return;
        }
        ui.set_busy(true);
        ui.set_error("".into());
        let weak = weak.clone();
        let store = store.clone();
        std::thread::spawn(move || {
            gallery::load(weak.clone());
            let result =
                std::panic::catch_unwind(index::scan).unwrap_or_else(|_| Err("scan failed".into()));
            let _ = weak.upgrade_in_event_loop(move |app| {
                let ui = app.global::<KaiPai>();
                ui.set_busy(false);
                match result {
                    Err(e) => {
                        log::warn!("KaiPai library: {e}");
                        ui.set_error("kaipai.failed".into());
                    }
                    Ok(mut items) => {
                        if items.is_empty() {
                            ui.set_error("kaipai.emptySync".into());
                        }
                        let model = pages(&items);
                        gallery::link(&app, &items);
                        for item in &mut items {
                            item.image = None;
                        }
                        *store.lock().unwrap() = items;
                        ui.set_pages(model);
                    }
                }
            });
        });
    });
    Shelf(assets)
}

impl Shelf {
    pub(crate) fn choose(&self, studio: &mut Studio, key: i32, apply: bool) {
        if studio.session.is_none() {
            return;
        }
        if key < 0 {
            gallery::pack(studio, key);
            return;
        }
        let assets = self.0.lock().unwrap();
        let Some(asset) = assets.get(key as usize) else {
            return;
        };
        if let Action::Audio(path) = &asset.action {
            if !path.is_file() {
                studio.notify(&t("kaipai.missing"), true);
            } else if apply {
                studio.place_sound(&asset.name, path, None, f64::from(studio.playhead.max(0.)));
            } else {
                studio.preview_file(&format!("kp:{}", path.display()), &asset.name, path);
            }
            return;
        }
        if !apply {
            return;
        }
        studio.flush_commit();
        if matches!(asset.action, Action::Push) {
            studio.apply_transition("concat.push");
            return;
        }
        let at = doc_view::tick(f64::from(studio.playhead.max(0.)));
        if asset.group == "dress" {
            match apply::dress(&studio.document, asset, |lane| studio.lane_locked(lane)) {
                Ok(cmd) => {
                    studio.apply(cmd);
                }
                Err("kaipai.needCaptions") => gallery::first_look(studio, asset),
                Err(e) => studio.notify(&t(e), true),
            }
            return;
        }
        let selected = studio
            .sole_selection()
            .and_then(|s| doc_view::parse::<ItemId>(&s));
        if selected
            .and_then(|id| doc_view::item(studio.doc(), id))
            .is_some_and(|item| studio.lane_locked(item.lane))
        {
            studio.notify(&t("kaipai.syncError"), true);
            return;
        }
        let result = apply::plan(&studio.document, asset, at, selected);
        match result {
            Ok((command, ids)) => {
                let before = studio.revision;
                studio.apply(command);
                if studio.revision != before {
                    studio.selection = ids;
                    studio.notify(&t("kaipai.saved"), false);
                }
            }
            Err(e) => studio.notify(&t(e), true),
        }
    }
}
