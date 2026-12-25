// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;
fn apply(doc: &Document<Model>, plan: Plan) -> Document<Model> {
    match plan {
        Plan::Select(id) => {
            concat_doc::commands::made(
                doc,
                &concat_doc::commands::Command::SelectTimeline { sequence: id },
            )
            .unwrap()
            .0
        }
        Plan::Create(d, _, _) => d.commit().unwrap().into_document(),
        Plan::Captions => panic!("unexpected transcription"),
    }
}
#[test]
fn positioning_respects_portrait_width_and_original_words() {
    let mut t = Title {
        content: "四步剪好这个视频".into(),
        font_size: 0.2,
        ..Default::default()
    };
    adaptive::fit(&mut t, 9. / 16., 0.8);
    assert!(t.font_size < 0.06);
    assert_eq!(t.content, "四步剪好这个视频");
    let mut off = Item::new(
        "t1".parse().unwrap(),
        Tick::ZERO,
        TickDur::from_display_seconds(1.).unwrap().to_len().unwrap(),
        Content::Title(t.clone()),
    );
    off.picture.offset_x.value = 0.30;
    t.plate_padding_x = 0.02;
    adaptive::fit_caption(&mut t, 9. / 16., &off, 0.04);
    assert!(t.font_size < 0.018 && t.plate_padding_x < 0.01);
    assert_eq!(t.max_width, 0.);
}
#[test]
#[ignore = "requires the local P4 templates and media"]
fn installed_pack() {
    let root = PathBuf::from(std::env::var_os("USERPROFILE").unwrap()).join("Videos/Concat");
    // Derive the pristine take in memory. The real demo folder can be edited
    // while this test is running, and must not be a fixture.
    let r = Recipe::load(&root, 0).unwrap();
    let mut d = Document::<Model>::new().begin("Raw", Origin(0));
    let seq = d.mint().unwrap();
    let track = d.mint().unwrap();
    let clip = d.mint().unwrap();
    let file = d.mint().unwrap();
    let media = r
        .doc
        .media
        .iter()
        .find(|(_, m)| m.kind == MediaKind::Video)
        .unwrap()
        .1;
    d.sequences
        .insert(
            seq,
            Sequence::new("Source", r.doc.sequences.get(r.seq).unwrap().frame.clone()),
        )
        .unwrap();
    d.view.tabs.push(seq);
    d.view.showing = Some(seq);
    d.media.insert(file, media.clone()).unwrap();
    d.lanes
        .insert(track, Lane::new(seq, OrderKey::middle()))
        .unwrap();
    d.items
        .insert(
            clip,
            Item::new(
                track,
                Tick::ZERO,
                media.length.unwrap(),
                Content::Media(MediaCut::whole(file)),
            ),
        )
        .unwrap();
    let raw = d.commit().unwrap().into_document();
    let quick = caption_version(&raw, &root, &HashSet::new())
        .unwrap()
        .commit()
        .unwrap()
        .into_document();
    assert_eq!(rows(&quick, quick.view.showing.unwrap()).count(), 73);
    assert_eq!(origin(&quick), Some(seq));
    let mut doc = raw.clone();
    for style in [0, 1, 2, 0, 1, 2] {
        let now = std::time::Instant::now();
        let prev = doc.sequences.len();
        let edit = plan(&doc, &root, Some(style), &HashSet::new()).unwrap();
        if prev < 4 {
            assert!(matches!(edit, Plan::Create(_, true, 0)))
        } else {
            assert!(matches!(edit, Plan::Select(_)))
        }
        doc = apply(&doc, edit);
        let seq = doc.view.showing.unwrap();
        println!(
            "{}: {:?}, clips {}",
            STYLES[style].1,
            now.elapsed(),
            rows(&doc, seq).count()
        );
        assert_eq!(rows(&doc, seq).count(), [116, 99, 75][style]);
        let r = Recipe::load(&root, style).unwrap();
        let last_picture = rows(&r.doc, r.seq)
            .filter(|(id, _)| {
                r.roles
                    .get(&id.to_string())
                    .is_some_and(|kind| kind == "video")
            })
            .filter_map(|(_, item)| item.end())
            .max()
            .unwrap();
        assert_eq!(
            rows(&doc, seq).filter_map(|(_, i)| i.end()).max(),
            Some(last_picture)
        );
        let mut protected = 0;
        for ((_, item), (old, original)) in rows(&doc, seq).zip(rows(&r.doc, r.seq)) {
            assert_eq!(item.start, original.start);
            if original.end().unwrap() > last_picture {
                assert_eq!(r.roles[&old.to_string()], "audio");
                assert_eq!(item.end(), Some(last_picture));
            } else {
                assert_eq!(item.len, original.len);
            }
            let safe_title = style == 1
                && matches!(&original.content,Content::Title(t) if t.content.lines().count()>1 && item.picture!=original.picture);
            if safe_title {
                assert_eq!(item.picture.offset_y.value, -0.36);
            } else if style == 1
                && ["音乐", "网感视频", "视频吧"].contains(&original.name.trim())
                && original.picture.offset_y.keys.len() == 2
            {
                let mut expected = original.picture.clone();
                expected.offset_y.keys[0].value = expected.offset_y.value;
                assert_eq!(item.picture, expected);
                protected += 1;
            } else {
                assert_eq!(item.picture, original.picture);
            }
            assert_eq!(item.sound, original.sound);
            if let Content::Title(t) = &original.content {
                let mut expected = t.clone();
                if safe_title {
                    expected.font_size = expected.font_size.min(0.09);
                }
                assert!(matches!(&item.content,Content::Title(out) if out==&expected))
            }
            for m in item.media() {
                assert!(Path::new(&doc.media.get(m).unwrap().path).is_file());
            }
        }
        assert_eq!(protected, if style == 1 { 3 } else { 0 });
        assert!(rows(&raw, raw.view.showing.unwrap()).eq(rows(&doc, raw.view.showing.unwrap())));
        doc = concat_doc::file::read(concat_doc::file::write(&doc).as_bytes())
            .unwrap()
            .document;
    }
    assert_eq!(doc.sequences.len(), 4);
    let base = apply(&doc, plan(&doc, &root, None, &HashSet::new()).unwrap());
    assert_eq!(base.view.showing, Some(seq));
    let mut changed = base.begin("new content", Origin(0));
    changed
        .items
        .update(clip, |item| item.picture.scale.value = 1.15)
        .unwrap();
    let modified = changed.commit().unwrap().into_document();
    assert!(matches!(
        plan(&modified, &root, Some(0), &HashSet::new()).unwrap(),
        Plan::Captions
    ));
    let mut demo = Recipe::load(&root, 0).unwrap().doc;
    let mut draft = demo.begin("Correct caption", Origin(0));
    let source = demo.view.showing.unwrap();
    let first = rows(&demo, source)
        .find(|(_, i)| matches!(i.content, Content::Title(_)))
        .unwrap()
        .0;
    draft
        .items
        .update(first, |i| {
            if let Content::Title(t) = &mut i.content {
                t.content = "保留用户校对的稿件".into();
                t.words.clear();
                t.runs.clear();
            }
        })
        .unwrap();
    demo = draft.commit().unwrap().into_document();
    for style in 0..3 {
        let edit = plan(&demo, &root, Some(style), &HashSet::new()).unwrap();
        assert!(matches!(edit, Plan::Create(_, false, _)));
        let updated = apply(&demo, edit);
        assert!(rows(&updated, updated.view.showing.unwrap()).any(
            |(_, i)| matches!(&i.content,Content::Title(t) if t.content=="保留用户校对的稿件")
        ));
    }
}

#[test]
fn a_busy_template_is_not_implicitly_bilingual() {
    let mut p = Profile {
        name: "简洁黄白".into(),
        beats: vec![[100, 500]; 8],
        ..Default::default()
    };
    assert_ne!(p.layout(), 5);
    p.name = "高级红·双语".into();
    assert_eq!(p.layout(), 5);
}
#[test]
fn invalid_codes_are_not_paths() {
    let doc = Document::<Model>::new();
    for code in ["SEC../a", "SEC001", "SEC00001", "SEC１２"] {
        let p = Profile {
            code: code.into(),
            ..Default::default()
        };
        let err = plan_profile(
            &doc,
            Path::new("."),
            &p,
            &Palette::default(),
            &HashSet::new(),
        )
        .err()
        .unwrap();
        assert_eq!(err.to_string(), "Invalid template code");
    }
}
