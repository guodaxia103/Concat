// SPDX-License-Identifier: AGPL-3.0-or-later
//! Poster metadata and viewport-scoped covers for the material library.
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

impl Row {
    fn rank(&self, tag: &str) -> i32 {
        if let Some(&rank) = self.category_ranks.get(tag)
            && rank >= 0
        {
            return rank;
        }
        if tag == "热门"
            && let Some(rank) = self.hot_rank.and_then(|i| i32::try_from(i).ok())
        {
            return rank;
        }
        i32::MAX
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
    fn valid(s: &str) -> bool {
        !s.is_empty()
            && s.chars().count() <= 24
            && !matches!(s, "全部" | "收藏" | "我的" | "更多" | "网感模板")
    }
    let mut tags: Vec<String> = Vec::new();
    for tag in row.categories.iter().map(|s| s.trim()).filter(|s| valid(s)) {
        if !tags.iter().any(|t| t == tag) {
            tags.push(tag.to_owned());
            if tags.len() == 24 {
                break;
            }
        }
    }
    // Explicit inventory categories also let the user correct old estimates.
    // Older inventories may have section ranks without the category list.
    if tags.is_empty() {
        for (tag, rank) in &row.category_ranks {
            if *rank >= 0 && valid(tag) && tag.trim() == tag {
                tags.push(tag.clone());
            }
        }
        tags.sort();
        if row.hot_rank.is_some() {
            tags.retain(|tag| tag != "热门");
            tags.insert(0, "热门".into());
        }
        tags.truncate(24);
    }
    if tags.is_empty() {
        tags.push("kaipai.inferred".to_owned());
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

pub(super) fn inventory() -> Vec<Arc<Row>> {
    let Some(dir) = archive() else { return vec![] };
    let path = dir.join("inventory.json");
    match fs::symlink_metadata(&path) {
        Ok(m) if m.is_file() && m.len() <= 2_000_000 => (),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return vec![],
        _ => {
            log::warn!("Unreadable or oversized template inventory");
            return vec![];
        }
    }
    fs::read(path)
        .and_then(|b| parse_rows(&b))
        .unwrap_or_else(|e| {
            log::warn!("Cannot read template inventory: {e}");
            vec![]
        })
}

fn parse_rows(bytes: &[u8]) -> std::io::Result<Vec<Arc<Row>>> {
    let input: Vec<serde_json::Value> = serde_json::from_slice(bytes)?;
    let count = input.len();
    let mut seen = HashSet::new();
    let rows: Vec<Row> = input
        .into_iter()
        .filter_map(|v| serde_json::from_value::<Row>(v).ok())
        .filter(|r| {
            concat_host::kaipai::manifest::valid_template_code(&r.code)
                && seen.insert(r.code.clone())
        })
        .collect();
    if count != rows.len() {
        log::warn!(
            "Skipped {} invalid or duplicate template entries",
            count - rows.len()
        );
    }
    Ok(rows.into_iter().map(Arc::new).collect())
}

fn favorites(path: &Path, toggle: Option<&str>) -> std::io::Result<HashSet<String>> {
    // Serialize the entire read/modify/replace, including across editor processes.
    let _lock = if toggle.is_some() {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let file = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("lock"))?;
        file.lock()?;
        Some(file)
    } else {
        None
    };
    let mut ids: HashSet<String> = match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => HashSet::new(),
        Err(e) => return Err(e),
    };
    if let Some(code) = toggle {
        if !ids.remove(code) {
            ids.insert(code.to_owned());
        }
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut file = fs::File::create_new(&tmp)?;
        let result = (|| {
            serde_json::to_writer(&mut file, &ids)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result?;
    }
    Ok(ids)
}

type FavoriteRequests = Arc<Mutex<std::collections::VecDeque<Option<String>>>>;

// Keep the current request at the front until its result is posted.
// A burst of clicks shares one worker, in order. Never wait on disk or
// another editor's file lock while holding the queue or the window thread.
fn update_saved(app: &App, queue: &FavoriteRequests, code: Option<String>) {
    {
        let mut requests = queue.lock().unwrap();
        requests.push_back(code);
        if requests.len() > 1 {
            return;
        }
    }
    let requests = queue.clone();
    let weak = app.as_weak();
    let started = std::thread::Builder::new()
        .name("concat favorites".into())
        .spawn(move || {
            let path = dirs::data_local_dir().map(|p| p.join("Concat/kaipai-favorites.json"));
            loop {
                let code = requests.lock().unwrap().front_mut().unwrap().take();
                let result = path
                    .as_deref()
                    .ok_or_else(|| std::io::Error::other("missing local data directory"))
                    .and_then(|path| favorites(path, code.as_deref()));
                let _ = weak.upgrade_in_event_loop(move |app| publish_saved(&app, result));
                let mut requests = requests.lock().unwrap();
                requests.pop_front();
                if requests.is_empty() {
                    break;
                }
            }
        });
    if let Err(e) = started {
        queue.lock().unwrap().clear();
        publish_saved(app, Err(e));
    }
}

fn publish_saved(app: &App, result: std::io::Result<HashSet<String>>) {
    let ui = app.global::<KaiPai>();
    match result {
        Ok(ids) => {
            if ui.get_error() == "kaipai.favoritesError" {
                ui.set_error("".into());
            }
            ui.set_saved(strings(ids))
        }
        Err(e) => {
            log::warn!("Template favorites: {e}");
            ui.set_error("kaipai.favoritesError".into());
        }
    }
}

pub(super) const FIRST_LOCAL: i32 = -1000;
pub(super) fn load(weak: slint::Weak<App>, profiles: Profiles, mut rows: Vec<Arc<Row>>) {
    for &(id, name, _) in &STYLES {
        if !rows.iter().any(|r| r.code == id) {
            rows.push(Arc::new(Row {
                profile: Profile {
                    code: id.into(),
                    name: name.into(),
                    ..Default::default()
                },
                categories: vec![],
                hot_rank: None,
                category_ranks: Default::default(),
            }));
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
            p.is_file().then_some(p)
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
    let covers: Vec<_> = items.iter_mut().map(|(_, path, _)| path.take()).collect();
    let _ = weak.upgrade_in_event_loop(move |app| {
        let mut catalog = Vec::with_capacity(items.len());
        let ui = app.global::<KaiPai>();
        let mut kinds = Vec::new();
        let posters = items
            .into_iter()
            .enumerate()
            .map(|(i, (r, _, s))| {
                let tags = categories(&r);
                for tag in &tags {
                    if !kinds.contains(tag) {
                        kinds.push(tag.clone());
                    }
                }
                catalog.push(r.clone());
                KpPoster {
                    ranks: ModelRc::new(VecModel::from(
                        tags.iter().map(|tag| r.rank(tag)).collect::<Vec<_>>(),
                    )),
                    categories: strings(tags),
                    native: Default::default(),
                    poster_index: i as i32,
                    key: s.map_or(FIRST_LOCAL - i as i32, |n| -2 - n as i32),
                    name: r.name.as_str().into(),
                    code: r.code.as_str().into(),
                    ..Default::default()
                }
            })
            .collect::<Vec<_>>();
        let mut labels = category_order(&kinds);
        labels.retain(|s| kinds.contains(s));
        *profiles.lock().unwrap() = catalog;
        install_covers(&app, covers);
        ui.set_categories(strings(labels));
        ui.set_posters(ModelRc::new(VecModel::from(posters)));
    });
}

// Keep decoded pixels out of the filter and its category duplicates. Dropping
// a ticket cancels queued work and invalidates late results, including on sync.
fn install_covers(app: &App, paths: Vec<Option<PathBuf>>) {
    let ui = app.global::<KaiPai>();
    ui.set_covers(ModelRc::new(VecModel::from(vec![
        Image::default();
        paths.len()
    ])));
    let live = std::cell::RefCell::new(std::collections::HashMap::<usize, Arc<()>>::new());
    let weak = app.as_weak();
    ui.on_view_covers(move |cards, start, end| {
        let Some(app) = weak.upgrade() else { return };
        let model = app.global::<KaiPai>().get_covers();
        let needed: HashSet<_> = cards
            .iter()
            .take_while(|p| p.top < end)
            .filter(|p| p.top >= start && p.native.is_empty())
            .map(|p| p.poster_index as usize)
            .collect();
        let mut live = live.borrow_mut();
        live.retain(|i, _| {
            if needed.contains(i) {
                return true;
            }
            model.set_row_data(*i, Image::default());
            false
        });
        for i in needed {
            let Some(Some(path)) = paths.get(i) else {
                continue;
            };
            let std::collections::hash_map::Entry::Vacant(slot) = live.entry(i) else {
                continue;
            };
            let ticket = Arc::downgrade(slot.insert(Arc::new(())));
            let path = path.clone();
            let weak = weak.clone();
            concat_host::scheduler().submit(concat_media::Priority::Artwork, move || {
                if ticket.strong_count() == 0 {
                    return;
                }
                let Some(im) = index::picture(&path) else {
                    return;
                };
                let buffer = pixels(im);
                let _ = weak.upgrade_in_event_loop(move |app| {
                    if ticket.upgrade().is_some() {
                        app.global::<KaiPai>()
                            .get_covers()
                            .set_row_data(i, Image::from_rgba8(buffer));
                    }
                });
            });
        }
    });
}

// Lookup by material id, never translated name or a position in a filtered list.
pub(super) fn palette(row: &Profile, assets: &[Asset]) -> Palette {
    let mut palette = Palette::default();
    for id in row
        .material_ids()
        .collect::<std::collections::BTreeSet<_>>()
    {
        let Some(asset) = assets
            .iter()
            .find(|a| matches!(a.group, "text" | "caption") && a.package_id.as_deref() == Some(id))
        else {
            continue;
        };
        let Action::Layers(parts) = &asset.action else {
            continue;
        };
        let Some(part) = parts.first() else { continue };
        if let Some(title) = doc_view::title(&part.item) {
            palette.material_ids.push(id.to_owned());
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
    let requests = FavoriteRequests::default();
    update_saved(app, &requests, None);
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
        update_saved(&app, &requests, Some(code.to_string()));
    });
}
use std::sync::atomic::{AtomicU64, Ordering};

fn locks(studio: &Studio) -> HashSet<LaneId> {
    studio
        .document
        .lanes
        .ids()
        .filter(|id| studio.lane_locked(*id))
        .collect()
}

// The host also drops work when the project epoch changes. A newer request,
// sync, active gesture, document edit or lock change invalidates this snapshot.
fn schedule<T: Send + 'static>(
    studio: &mut Studio,
    serial: Arc<AtomicU64>,
    work: impl FnOnce(&Document<Doc>, &Path, &HashSet<LaneId>) -> T + Send + 'static,
    then: impl FnOnce(&mut Studio, T) + Send + 'static,
) {
    let Some(root) = dirs::video_dir() else {
        return;
    };
    studio.flush_commit();
    let ticket = serial.load(Ordering::Acquire);
    let document = studio.document.clone();
    let locked = locks(studio);
    let current = serial.clone();
    spawn_long_in_project(
        move || {
            if current.load(Ordering::Acquire) != ticket {
                return None;
            }
            let result = work(&document, &root.join("Concat"), &locked);
            Some((document, locked, result))
        },
        move |studio, _, _, planned| {
            let Some((doc, locked, result)) = planned else {
                return;
            };
            if serial.load(Ordering::Acquire) != ticket {
                return;
            }
            if studio.echo.is_some()
                || !Document::ptr_eq(&studio.document, &doc)
                || locks(studio) != locked
            {
                studio.notify(&asset_text("kaipai.syncError"), true);
                return;
            }
            then(studio, result);
        },
    );
}

pub(super) fn pack(
    studio: &mut Studio,
    key: i32,
    assets: &Assets,
    profile: Option<Arc<Row>>,
    serial: Arc<AtomicU64>,
) {
    let presets = profile
        .as_ref()
        .map(|p| palette(p, &assets.lock().unwrap().items));
    let now = std::time::Instant::now();
    schedule(
        studio,
        serial,
        move |doc, root, locked| {
            let result = if let (Some(row), Some(presets)) = (profile, presets) {
                pack::plan_profile(doc, root, &row, &presets, locked)
            } else if key == -1 {
                pack::plan(doc, root, None, locked)
            } else {
                let index = key
                    .checked_neg()
                    .and_then(|v| usize::try_from(v - 2).ok())
                    .ok_or("kaipai.packFail")?;
                pack::plan(doc, root, Some(index), locked)
            };
            result.map_err(|e| {
                if e.is::<pack::MissingPresets>() {
                    "kaipai.presetsMissing"
                } else {
                    log::warn!("pack unavailable: {e}");
                    "kaipai.packFail"
                }
            })
        },
        move |studio, result| {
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
                Err(key) => studio.notify(&asset_text(key), true),
            }
            log::debug!("KaiPai planning and timeline switch: {:?}", now.elapsed());
        },
    );
}

pub(super) fn first_look(studio: &mut Studio, asset: &Asset, serial: Arc<AtomicU64>) {
    let Action::Layers(parts) = &asset.action else {
        return;
    };
    let Some(first) = parts.first().cloned() else {
        return;
    };
    schedule(
        studio,
        serial,
        move |doc, root, locked| {
            let mut draft =
                pack::caption_version(doc, root, locked).map_err(|_| "kaipai.needCaptions")?;
            let command = apply::dress_with(draft.tables(), &first, |lane| locked.contains(&lane))?;
            concat_doc::commands::apply(&mut draft, &command).map_err(|_| "kaipai.syncError")?;
            Ok::<_, &'static str>(draft)
        },
        |studio, result| {
            let draft = match result {
                Ok(draft) => draft,
                Err(key) => {
                    studio.notify(&asset_text(key), true);
                    return;
                }
            };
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
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opaque_ids_survive_bad_rows_and_large_inventories() {
        let mut rows = vec![serde_json::json!({"code":"SEC/1"}), serde_json::Value::Null];
        rows.extend((9999..10512).map(|n| serde_json::json!({"code":format!("SEC{n}")})));
        rows.push(rows[2].clone());
        let parsed = parse_rows(&serde_json::to_vec(&rows).unwrap()).unwrap();
        assert_eq!(parsed.len(), 513);
        assert_eq!(parsed[1].code, "SEC10000");
    }

    #[test]
    fn favorites_merge_concurrent_edits_and_preserve_unreadable_content() {
        let root = std::env::temp_dir().join(format!("concat-favorites-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let path = root.join("list.json");
        std::thread::scope(|scope| {
            for id in ["a", "b"] {
                let path = &path;
                scope.spawn(move || favorites(path, Some(id)).unwrap());
            }
        });
        assert_eq!(favorites(&path, None).unwrap().len(), 2);
        fs::write(&path, "[").unwrap();
        assert!(favorites(&path, Some("c")).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"[");
        fs::remove_dir_all(root).unwrap();
    }
}
