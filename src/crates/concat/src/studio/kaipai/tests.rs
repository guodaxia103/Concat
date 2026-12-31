// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;
use crate::doc_view::bench::Bench;

fn sample(bench: &Bench) -> Part {
    let title = Title {
        content: "模板".into(),
        font_family: "KaiPai test".into(),
        ..Title::default()
    };
    Part {
        item: Item::new(
            bench.main_lane(),
            Tick::ZERO,
            doc_view::len(3.),
            Content::Title(title),
        ),
        font: None,
        media: None,
    }
}
fn test_asset(group: &'static str, parts: Vec<Part>) -> Asset {
    Asset {
        package_id: None,
        group,
        name: String::new(),
        name_key: "",
        detail_key: "",
        detail: String::new(),
        action: Action::Layers(parts),
    }
}
#[test]
fn one_batch_adds_a_template_and_preserves_the_selected_text() {
    let mut bench = Bench::new();
    let part = sample(&bench);
    let mut other = part.clone();
    doc_view::title_mut(&mut other.item).unwrap().content = "用户的原文".into();
    let asset = test_asset("template", vec![part.clone(), other]);
    let (cmd, ids) = apply::plan(&bench.document, &asset, doc_view::tick(4.), None).unwrap();
    bench.apply(&cmd);
    assert_eq!(ids.len(), 2);
    let id = doc_view::parse::<ItemId>(&ids[1]).unwrap();
    let caption = test_asset("caption", vec![part]);
    let (cmd, _) = apply::plan(&bench.document, &caption, Tick::ZERO, Some(id)).unwrap();
    bench.apply(&cmd);
    let item = doc_view::item(bench.doc(), id).unwrap();
    assert_eq!(doc_view::title(item).unwrap().content, "用户的原文");
    assert_eq!(item.start, doc_view::tick(4.));
    assert_eq!(doc_view::items(bench.doc()).len(), 2);
}
#[test]
fn a_missing_file_never_leaves_half_a_template() {
    let bench = Bench::new();
    let mut missing = sample(&bench);
    missing.font = Some(("Absent".into(), String::new()));
    let asset = test_asset("template", vec![sample(&bench), missing]);
    assert!(apply::plan(&bench.document, &asset, Tick::ZERO, None).is_err());
    assert!(doc_view::items(bench.doc()).is_empty());
}
#[test]
#[ignore = "requires installed KaiPai packages and local sample projects"]
fn installed_assets_round_trip() {
    let catalog = gallery::inventory();
    let assets = index::scan(&catalog).unwrap();
    if !catalog.is_empty() {
        let mut inferred = 0;
        let mut available = 0;
        for row in &catalog {
            if concat_host::kaipai::pack::STYLES
                .iter()
                .any(|s| s.0 == row.code)
            {
                continue;
            }
            if let Some(asset) = assets.iter().find(|a| {
                a.group == "dress" && (a.name == row.name || a.detail.ends_with(&row.code))
            }) {
                available += 1;
                inferred += usize::from(asset.detail_key == "kaipai.inferred");
            } else {
                println!("preview only: {}", row.code);
            }
        }
        println!(
            "Posters: {}, styles: {available}, inferred: {inferred}",
            catalog.len()
        );
    }
    let mut counts = BTreeMap::new();
    let mut seen = HashSet::new();
    let mut failures = vec![];
    for asset in &assets {
        *counts.entry(asset.group).or_insert(0) += 1;
        if asset.group == "dress" {
            continue;
        }
        let mut bench = Bench::new();
        let selected = match &asset.action {
            Action::Audio(path) => {
                assert!(media::probe(&path.to_string_lossy()).is_ok());
                continue;
            }
            Action::Push => {
                assert!(Catalogue::builtin().get("concat.push").is_some());
                continue;
            }
            Action::Cover => continue,
            Action::Camera(_) => {
                let media = bench.add_media("camera", model::MediaKind::Video, 10.);
                Some(bench.add_clip(media, bench.main_lane(), 0.))
            }
            Action::Layers(_) => None,
        };
        if !seen.insert((asset.group, asset.name.clone(), asset.detail.clone())) {
            failures.push(format!("duplicate {}", asset.detail));
        }
        let Ok((cmd, ids)) = apply::plan(&bench.document, asset, doc_view::tick(1.), selected)
        else {
            failures.push(format!("plan {} {}", asset.group, asset.detail));
            continue;
        };
        if let Err(e) = bench.try_apply(&cmd) {
            failures.push(format!("{} {e}", asset.detail));
            continue;
        }
        for id in ids {
            assert!(doc_view::item(bench.doc(), doc_view::parse(&id).unwrap()).is_some());
        }
        let saved = concat_doc::file::write(&bench.document);
        let reopened = concat_doc::file::read(saved.as_bytes()).unwrap();
        assert_eq!(reopened.document.items.len(), bench.document.items.len());
    }
    let mut painter = index::Painter::default();
    let count = assets
        .iter()
        .enumerate()
        .filter(|(_, a)| !matches!(a.group, "template" | "cover" | "audio"))
        .filter(|(key, _)| painter.paint(&assets, *key).is_some())
        .count();
    assert!(count > 0);
    println!("catalog {counts:?}, {count} on-demand thumbnails");
    for group in [
        "text", "caption", "font", "sticker", "motion", "template", "audio", "cut", "effect",
    ] {
        assert!(counts.contains_key(group), "{group}");
    }
    assert!(failures.is_empty(), "{failures:?}");
    // Work on a throwaway copy of the document, never the user's project.
    let p = std::env::var_os("CONCAT_TEST_PROJECT")
        .expect("set CONCAT_TEST_PROJECT to a captioned project.concat");
    let mut doc = concat_doc::file::read(&std::fs::read(p).unwrap())
        .unwrap()
        .document;
    let caption_data = |d: &Document<Doc>| {
        doc_view::items(d)
            .into_iter()
            .filter_map(|(id, item)| {
                let title = doc_view::title(item)?;
                Some((
                    id,
                    item.start,
                    item.len,
                    item.picture.clone(),
                    title.content.clone(),
                    title.runs.clone(),
                    title.words.clone(),
                ))
            })
            .collect::<Vec<_>>()
    };
    let before = caption_data(&doc);
    assert!(!before.is_empty(), "a captioned sequence is required");
    let looks = assets
        .iter()
        .filter(|a| a.group == "dress")
        .collect::<Vec<_>>();
    assert!(looks.len() >= 2);
    assert!(apply::dress(&doc, looks[0], |_| true).is_err());
    let mut first = None;
    let count = (doc.items.len(), doc.lanes.len());
    for look in &looks {
        let edit = apply::dress(&doc, look, |_| false).unwrap();
        let next = concat_doc::commands::made(&doc, &edit).unwrap().0;
        assert_eq!(caption_data(&next), before);
    }
    for asset in [looks[0], looks[1], looks[0]] {
        let now = std::time::Instant::now();
        let cmd = apply::dress(&doc, asset, |_| false).unwrap();
        doc = concat_doc::commands::made(&doc, &cmd).unwrap().0;
        println!("restyle {} took {:?}", asset.detail, now.elapsed());
        assert_eq!(caption_data(&doc), before);
        assert_eq!((doc.items.len(), doc.lanes.len()), count);
        let titles = doc_view::items(&doc)
            .into_iter()
            .filter_map(|(_, item)| doc_view::title(item).cloned())
            .collect::<Vec<_>>();
        if std::ptr::eq(asset, looks[0]) {
            assert_eq!(first.get_or_insert(titles.clone()), &titles);
        }
    }
}

#[test]
fn single_assets_belong_only_to_their_native_shelves() {
    use slint::Model as _;
    let bench = Bench::new();
    let groups = [
        "caption", "dress", "audio", "text", "font", "motion", "cut", "effect", "sticker",
        "template", "cover",
    ];
    let assets = groups
        .into_iter()
        .map(|group| test_asset(group, vec![sample(&bench)]))
        .collect::<Vec<_>>();
    let pages = pages(&assets);
    let kinds = |index| {
        pages
            .row_data(index)
            .unwrap()
            .sections
            .iter()
            .map(|s| s.kind.to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(kinds(1), ["text", "font", "motion"]);
    assert_eq!(kinds(2), ["sticker"]);
    assert_eq!(kinds(3), ["cut"]);
    assert_eq!(kinds(4), ["effect"]);
    assert!(kinds(6).is_empty());
    assert_eq!(kinds(8), ["audio"]);
    assert_eq!(kinds(9), ["caption", "dress"]);
}

#[test]
#[ignore = "requires local KaiPai inventory and demo imports"]
fn every_local_poster_builds_a_reusable_editable_version() {
    use concat_host::kaipai::pack::{self, Plan};
    let root = dirs::video_dir().unwrap().join("Concat");
    let profiles = gallery::inventory();
    let assets = index::scan(&profiles).unwrap();
    assert!(!profiles.is_empty());
    let projects = std::env::var_os("CONCAT_TEST_PROJECTS")
        .expect("set CONCAT_TEST_PROJECTS to project.concat paths");
    for path in std::env::split_paths(&projects) {
        let doc = concat_doc::file::read(&std::fs::read(&path).unwrap())
            .unwrap()
            .document;
        for profile in &profiles {
            let palette = gallery::palette(profile, &assets);
            let call = |d: &Document<Doc>| {
                pack::plan_profile(d, &root, profile, &palette, &HashSet::new())
                    .unwrap_or_else(|e| panic!("{}: {e}", profile.code))
            };
            let Plan::Create(draft, _, missing) = call(&doc) else {
                panic!("{}", profile.code)
            };
            assert_eq!(missing, 0, "{}", profile.code);
            let result = draft.commit().unwrap().into_document();
            assert_eq!(result.sequences.len(), doc.sequences.len() + 1);
            let saved = concat_doc::file::write(&result);
            let reopened = concat_doc::file::read(saved.as_bytes()).unwrap().document;
            assert!(matches!(call(&reopened),Plan::Select(id) if Some(id)==reopened.view.showing));
        }
        println!("{} × {} poster switches", path.display(), profiles.len());
    }
}

#[test]
fn poster_categories_prefer_catalogue_data_and_keep_favorites_separate() {
    let row: gallery::Row = serde_json::from_str(
        r#"{"code":"SEC0002","name":"极简绿","categories":["收藏","视频日记","全部"," 视频日记 "],"category_ranks":{"旧标签":0}}"#,
    )
    .unwrap();
    assert_eq!(gallery::categories(&row), ["视频日记"]);
    let row: gallery::Row = serde_json::from_str(
        r#"{"code":"SEC0005","hot_rank":1,"category_ranks":{"Vlog":2,"收藏":1,"错误":-1}}"#,
    )
    .unwrap();
    assert_eq!(gallery::categories(&row), ["热门", "Vlog"]);
    let mut row: gallery::Row =
        serde_json::from_str(r#"{"code":"SEC0006","name":"马年·可换色·双语·蓝金"}"#).unwrap();
    let tags = gallery::categories(&row);
    assert_eq!(tags, ["kaipai.inferred"]);
    row.profile.name = "Translated".into();
    assert_eq!(gallery::categories(&row), tags);
}

#[test]
fn template_strip_starts_with_hot_and_keeps_the_desktop_order() {
    let labels = gallery::category_order(&["最新".into(), "专题".into()]);
    assert_eq!(
        &labels[..8],
        [
            "热门",
            "最新",
            "视频日记",
            "AI画中画",
            "Vlog",
            "双语",
            "随心换色",
            "SVIP"
        ]
    );
    assert_eq!(labels[17], "节日");
    assert_eq!(labels[18], "专题");
    assert!(!labels.iter().any(|s| s == "收藏" || s == "全部"));
}

#[test]
fn category_grid_preserves_membership_rank_and_incomplete_rows() {
    use crate::ui::KpPoster;
    use slint::{ModelRc, VecModel};
    let labels: [slint::SharedString; 2] = ["热门".into(), "最新".into()];
    let first = KpPoster {
        code: "SEC0001".into(),
        categories: ModelRc::new(VecModel::from(labels.to_vec())),
        ranks: ModelRc::new(VecModel::from(vec![1, 0])),
        ..Default::default()
    };
    let other = KpPoster {
        code: "SEC0002".into(),
        categories: ModelRc::new(VecModel::from(vec![labels[0].clone()])),
        ranks: ModelRc::new(VecModel::from(vec![0])),
        ..Default::default()
    };
    let items = vec![first, other];
    let grid = gallery::layout(items.clone(), &labels, 3, 160.);
    assert_eq!(grid.len(), 3);
    assert_eq!(grid[0].code.as_str(), "SEC0002");
    assert_eq!(grid[1].code, grid[2].code);
    assert_eq!((grid[1].column, grid[1].top), (1, 0.));
    assert_eq!((grid[2].column, grid[2].top), (0, 180.));
    let narrow = gallery::layout(items.clone(), &labels, 1, 160.);
    assert_eq!(narrow[2].top, 340.);
    let flat = gallery::layout(items, &[], 3, 160.);
    assert_eq!(flat.len(), 2);
    assert_eq!(flat[1].top, 0.);
}

#[test]
fn dress_respects_native_caption_identity_locks_and_undo() {
    use concat_doc::{Budget, Entry, History, Origin};
    let bench = Bench::new();
    let lane = bench.main_lane();
    let asset = test_asset("dress", vec![sample(&bench)]);
    let mut draft = bench.document.begin("Captions", Origin(0));
    let mut own = sample(&bench).item;
    own.own_title = true;
    own.picture.offset_x.value = 0.2;
    let title = doc_view::title_mut(&mut own).unwrap();
    title.font_family = "Original".into();
    draft
        .lanes
        .update(lane, |l| {
            l.captions = Some(model::CaptionLook::of(title, 0.2))
        })
        .unwrap();
    let id = draft.mint().unwrap();
    draft.items.insert(id, own.clone()).unwrap();
    let only = draft.commit().unwrap().into_document();
    assert!(matches!(
        apply::dress(&only, &asset, |_| false),
        Err("kaipai.needCaptions")
    ));
    let mut draft = only.begin("Mixed", Origin(0));
    let cue = draft.mint().unwrap();
    let mut caption = own.clone();
    caption.own_title = false;
    caption.start = doc_view::tick(4.);
    draft.items.insert(cue, caption.clone()).unwrap();
    let mixed = draft.commit().unwrap().into_document();
    assert!(matches!(
        apply::dress(&mixed, &asset, |_| true),
        Err("kaipai.needCaptions")
    ));
    let edit = apply::dress(&mixed, &asset, |_| false).unwrap();
    let mut history = History::<Doc, (), ()>::new(mixed, Budget::default());
    let commit = concat_doc::commands::run(history.current(), &edit, Origin(0))
        .unwrap()
        .commit
        .unwrap();
    history
        .record(commit, Entry::new(vec![()], (), ()))
        .unwrap();
    assert_eq!(doc_view::item(history.current(), id), Some(&own));
    assert_ne!(doc_view::item(history.current(), cue), Some(&caption));
    let restored = history.undo().unwrap().document;
    assert_eq!(doc_view::item(&restored, id), Some(&own));
    assert_eq!(doc_view::item(&restored, cue), Some(&caption));
}

#[test]
fn palette_uses_structured_package_id_without_parsing_translated_details() {
    let bench = Bench::new();
    let mut asset = test_asset("text", vec![sample(&bench)]);
    asset.package_id = Some("123".into());
    asset.detail = "Different label · 456".into();
    let p = concat_host::kaipai::pack::Profile {
        candidate: vec!["456".into(), "123".into()],
        ..Default::default()
    };
    let palette = gallery::palette(&p, &[asset]);
    assert_eq!(palette.material_ids, ["123"]);
    assert_eq!(palette.looks.len(), 1);
}

#[test]
fn preview_cache_shares_source_pixels_and_evicts_old_cards() {
    let mut items: Vec<_> = (0..=index::MAX_PREVIEWS)
        .map(|_| Asset {
            package_id: None,
            group: "cut",
            name: String::new(),
            name_key: "",
            detail_key: "",
            detail: String::new(),
            action: Action::Push,
        })
        .collect();
    // An inferred dress and the text card use the same package. The second
    // request has no independent drawing and must reuse the first buffer.
    items[0].group = "text";
    items[1].group = "dress";
    items[0].package_id = Some("123".into());
    items[1].package_id = Some("123".into());
    let mut painter = index::Painter::default();
    let bench = Bench::new();
    items[0].action = Action::Layers(vec![sample(&bench)]);
    let (first, _) = painter.paint(&items, 0).unwrap();
    let (same, _) = painter.paint(&items, 1).unwrap();
    assert!(std::ptr::eq(first.as_slice(), same.as_slice()));
    for key in 2..index::MAX_PREVIEWS {
        assert!(painter.paint(&items, key).unwrap().1.is_none());
    }
    assert!(painter.paint(&items, 0).unwrap().1.is_none());
    assert_eq!(
        painter.paint(&items, index::MAX_PREVIEWS).unwrap().1,
        Some(1)
    );
    assert!(index::Painter::default().paint(&items, 1).is_none());
}
