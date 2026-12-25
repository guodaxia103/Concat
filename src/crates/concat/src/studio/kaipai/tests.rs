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
        group,
        name: String::new(),
        detail: String::new(),
        action: Action::Layers(parts),
        image: None,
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
    let assets = index::scan().unwrap();
    let catalog = gallery::inventory();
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
                inferred += usize::from(asset.detail.starts_with(&t("kaipai.inferred")));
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
    println!(
        "catalog {counts:?}, {} thumbnails",
        assets.iter().filter(|a| a.image.is_some()).count()
    );
    for group in [
        "text", "caption", "font", "sticker", "motion", "template", "audio", "cut", "effect",
    ] {
        assert!(counts.contains_key(group), "{group}");
    }
    assert!(failures.is_empty(), "{failures:?}");
    // Work on a throwaway copy of the document, never the user's project.
    let p = dirs::video_dir()
        .unwrap()
        .join("Concat/P4 · 轻透雅粉/project.concat");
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
    assert!(before.len() >= 72);
    let looks = assets
        .iter()
        .filter(|a| a.group == "dress")
        .collect::<Vec<_>>();
    assert!(looks.len() >= 5);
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
