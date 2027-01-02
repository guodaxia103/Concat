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
mod previews;
pub(crate) use locale::asset_text;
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
    package_id: Option<String>,
    group: &'static str,
    // Translate only UI labels. File names and user-authored text stay literal.
    name_key: &'static str,
    name: String,
    detail_key: &'static str,
    detail: String,
    action: Action,
}

type Assets = Arc<Mutex<Arc<previews::Catalog>>>;
type Profiles = Arc<Mutex<Vec<Arc<gallery::Row>>>>;
pub(crate) struct Shelf(Assets, Profiles, Arc<std::sync::atomic::AtomicU64>);

fn pixels(im: image::RgbaImage) -> SharedPixelBuffer<Rgba8Pixel> {
    SharedPixelBuffer::clone_from_slice(im.as_raw(), im.width(), im.height())
}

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
        (8, &["audio"][..]),
        (9, &["caption", "dress"][..]),
    ] {
        let mut sections = vec![];
        for &group in groups {
            let mut cards = vec![];
            for (key, asset) in assets.iter().enumerate().filter(|(_, a)| a.group == group) {
                cards.push(KpCard {
                    frames: poses(asset),
                    key: key as i32,
                    name_key: asset.name_key.into(),
                    detail_key: asset.detail_key.into(),
                    name: asset.name.as_str().into(),
                    detail: asset.detail.as_str().into(),
                    enabled: !matches!(asset.action, Action::Cover),
                    has_image: false,
                    cover: Image::default(),
                });
            }
            if !cards.is_empty() {
                sections.push(KpSection {
                    kind: group.into(),
                    label_key: format!("kaipai.{group}").into(),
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
    previews::connect(app, assets.clone());
    let shelf = Shelf(assets.clone(), Profiles::default(), Arc::default());
    let profiles = shelf.1.clone();
    let serial = shelf.2.clone();
    let store = assets;
    let weak = app.as_weak();
    app.global::<KaiPai>().on_sync(move || {
        let Some(app) = weak.upgrade() else { return };
        let ui = app.global::<KaiPai>();
        if ui.get_busy() {
            return;
        }
        serial.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        let profiles = profiles.clone();
        ui.set_busy(true);
        ui.set_error("".into());
        let weak = weak.clone();
        let store = store.clone();
        std::thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let rows = gallery::inventory();
                let items = index::scan(&rows)?;
                gallery::load(weak.clone(), profiles, rows);
                Ok::<_, String>(items)
            }))
            .unwrap_or_else(|_| Err("scan failed".into()));
            let _ = weak.upgrade_in_event_loop(move |app| {
                let ui = app.global::<KaiPai>();
                ui.set_busy(false);
                match result {
                    Err(e) => {
                        log::warn!("KaiPai library: {e}");
                        ui.set_error("kaipai.failed".into());
                    }
                    Ok(items) => {
                        if items.is_empty() {
                            ui.set_error("kaipai.emptySync".into());
                        }
                        let model = pages(&items);
                        *store.lock().unwrap() = Arc::new(previews::Catalog::new(items));
                        ui.set_pages(model);
                    }
                }
            });
        });
    });
    shelf
}

impl Shelf {
    pub(crate) fn choose(&self, studio: &mut Studio, key: i32, apply: bool) {
        if studio.session.is_none() {
            return;
        }
        self.2.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        if key < 0 {
            let profile = usize::try_from(gallery::FIRST_LOCAL - key)
                .ok()
                .and_then(|i| self.1.lock().unwrap().get(i).cloned());
            gallery::pack(studio, key, &self.0, profile, self.2.clone());
            return;
        }
        let assets = self.0.lock().unwrap().clone();
        let Some(asset) = assets.items.get(key as usize) else {
            return;
        };
        if let Action::Audio(path) = &asset.action {
            if !path.is_file() {
                studio.notify(&asset_text("kaipai.missing"), true);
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
                Err("kaipai.needCaptions") => gallery::first_look(studio, asset, self.2.clone()),
                Err(e) => studio.notify(&asset_text(e), true),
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
            studio.notify(&asset_text("kaipai.syncError"), true);
            return;
        }
        let result = apply::plan(&studio.document, asset, at, selected);
        match result {
            Ok((command, ids)) => {
                let before = studio.revision;
                studio.apply(command);
                if studio.revision != before {
                    studio.selection = ids;
                    studio.notify(&asset_text("kaipai.saved"), false);
                }
            }
            Err(e) => studio.notify(&asset_text(e), true),
        }
    }
}
