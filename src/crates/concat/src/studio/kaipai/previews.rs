// SPDX-License-Identifier: AGPL-3.0-or-later
//! One background painter per material scan. Only visible tiles request work.
//! Inferred dress cards and their source share one preview for this scan.
use super::*;
use slint::Model as _;
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Catalog {
    pub items: Vec<Asset>,
    work: Mutex<Queue>,
}

#[derive(Default)]
struct Queue {
    pending: BTreeSet<usize>,
    // The running worker takes the painter, never the queue lock, while
    // loading system fonts and rasterizing. Idle scans own no thread.
    painter: Option<index::Painter>,
}

impl Catalog {
    pub(super) fn new(items: Vec<Asset>) -> Self {
        Self {
            items,
            work: Mutex::new(Queue {
                painter: Some(index::Painter::default()),
                ..Default::default()
            }),
        }
    }

    fn request(&self, key: usize, visible: bool) -> Option<index::Painter> {
        self.items.get(key)?;
        let mut work = self.work.lock().unwrap();
        if !visible {
            work.pending.remove(&key);
            return None;
        }
        work.pending.insert(key);
        work.painter.take()
    }
}

pub(super) fn connect(app: &App, assets: Assets) {
    let weak = app.as_weak();
    app.global::<KaiPai>().on_preview(move |key, visible| {
        let catalog = assets.lock().unwrap().clone();
        let Some(mut painter) = catalog.request(key as usize, visible) else {
            return;
        };
        let current = Arc::downgrade(&catalog);
        let store = assets.clone();
        let weak = weak.clone();
        concat_host::scheduler().submit(concat_media::Priority::Artwork, move || {
            while let Some(catalog) = current.upgrade() {
                let key = {
                    let mut work = catalog.work.lock().unwrap();
                    let Some(key) = work.pending.pop_first() else {
                        work.painter = Some(painter);
                        return;
                    };
                    key
                };
                let Some((image, expired)) = painter.paint(&catalog.items, key) else {
                    continue;
                };
                let scan = current.clone();
                let active = store.clone();
                if weak
                    .upgrade_in_event_loop(move |app| {
                        let Some(catalog) = scan.upgrade() else {
                            return;
                        };
                        if !Arc::ptr_eq(&catalog, &active.lock().unwrap()) {
                            return;
                        }
                        if let Some(old) = expired {
                            set_cover(&app, &catalog.items, old, None);
                        }
                        set_cover(&app, &catalog.items, key, Some(Image::from_rgba8(image)));
                    })
                    .is_err()
                {
                    return;
                }
            }
        });
    });
}

fn set_cover(app: &App, assets: &[Asset], key: usize, image: Option<Image>) {
    for page in app.global::<KaiPai>().get_pages().iter() {
        let Some(section) = page
            .sections
            .iter()
            .find(|s| s.kind.as_str() == assets[key].group)
        else {
            continue;
        };
        if let Some((row, mut card)) = section
            .cards
            .iter()
            .enumerate()
            .find(|(_, card)| card.key == key as i32)
        {
            card.has_image = image.is_some();
            card.cover = image.unwrap_or_default();
            section.cards.set_row_data(row, card);
        }
        return;
    }
}
