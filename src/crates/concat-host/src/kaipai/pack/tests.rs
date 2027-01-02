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
        let mut fitted = 0;
        for ((_, item), (old, original)) in rows(&doc, seq).zip(rows(&r.doc, r.seq)) {
            assert_eq!(item.start, original.start);
            if original.end().unwrap() > last_picture {
                assert_eq!(r.roles[&old.to_string()], "audio");
                assert_eq!(item.end(), Some(last_picture));
            } else {
                assert_eq!(item.len, original.len);
            }
            let mut picture = original.picture.clone();
            let mut size = None;
            if r.roles[&old.to_string()] == "title" && picture != item.picture {
                let Content::Title(t) = &item.content else {
                    panic!()
                };
                let half = t.content.lines().count() as f64 * t.line_height * t.font_size * 0.5;
                assert_eq!(item.start, Tick::ZERO);
                picture.offset_y.value = item.picture.offset_y.value;
                assert!(picture.offset_y.value - half >= -0.48);
                assert!(picture.offset_y.value + half < -0.24);
                size = Some(t.font_size);
                fitted += 1;
            } else if picture != item.picture {
                assert_eq!(r.roles[&old.to_string()], "caption");
                assert_eq!(picture.offset_y.keys.len(), 2);
                picture.offset_y.keys[0].value = picture.offset_y.value;
                protected += 1;
            }
            assert_eq!(item.picture, picture);
            assert_eq!(item.sound, original.sound);
            if let Content::Title(t) = &original.content {
                let mut expected = t.clone();
                if let Some(size) = size {
                    assert!(size < expected.font_size);
                    expected.font_size = size;
                }
                assert!(matches!(&item.content,Content::Title(out) if out==&expected))
            }
            for m in item.media() {
                assert!(Path::new(&doc.media.get(m).unwrap().path).is_file());
            }
        }
        assert_eq!(protected, if style == 1 { 3 } else { 0 });
        assert_eq!(fitted, if style == 1 { 1 } else { 0 });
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
    let layout = p.layout();
    let palette = Palette::default();
    let accent = p.accent(&palette);
    assert_ne!(layout, 5);
    p.name = "高级红·双语·画中画·综艺".into();
    assert_eq!(p.layout(), layout);
    assert_eq!(p.accent(&palette), accent);
    p.reference_style = Some("../SEC0054".into());
    assert_eq!(p.layout(), layout);
}

#[test]
fn inventory_can_override_inferred_layout_and_colour_independently_of_names() {
    let mut p: Profile = serde_json::from_str(
        r#"{"name":"高级红·双语","reference_style":"SEC0054","accent_rgb":[10,120,30]}"#,
    )
    .unwrap();
    let palette = Palette::default();
    assert_eq!(p.layout(), 5);
    assert_eq!(p.accent(&palette), Color::rgb(10, 120, 30));
    p.name = "Translated".into();
    assert_eq!(p.layout(), 5);
    assert_eq!(p.accent(&palette), Color::rgb(10, 120, 30));
}
#[test]
fn invalid_codes_are_not_paths() {
    let doc = Document::<Model>::new();
    for code in ["SEC../a", "SEC", "SEC1b", "SEC１２"] {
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

#[test]
fn zero_scene_evidence_beats_sound_count_and_side_position() {
    let p: Profile =
        serde_json::from_str(r#"{"scenes":0,"behind":3,"roles":[{"x":0.2,"y":0.7,"count":35}]}"#)
            .unwrap();
    assert_eq!(p.layout(), 4);
}

#[test]
fn placement_translates_stacked_lines_with_their_keys() {
    let p: Profile = serde_json::from_str(r#"{"roles":[{"x":0.76,"y":0.58,"count":30}]}"#).unwrap();
    let mut a = Item::new(
        "t1".parse().unwrap(),
        Tick::ZERO,
        TickDur::from_millis(900).unwrap().to_len().unwrap(),
        Content::Title(Title::default()),
    );
    a.picture.offset_y.value = 0.2;
    a.picture.offset_y.keys.push(Key::linear(Tick::ZERO, 0.23));
    let mut b = a.clone();
    b.picture.offset_y.value = 0.3;
    let cues = [("c1".parse().unwrap(), &a), ("c2".parse().unwrap(), &b)];
    let placed = placement::positions(&cues, placement::Anchors::observed(&p), 1.78, |_| true);
    let y = &placed[0].1.item.picture.offset_y;
    assert!((y.value - 0.03).abs() < 1e-6);
    assert!((y.keys[0].value - 0.06).abs() < 1e-6);
    assert!((placed[1].1.item.picture.offset_y.value - y.value - 0.10).abs() < 1e-6);
    let portrait =
        placement::positions(&cues, placement::Anchors::observed(&p), 9. / 16., |_| true);
    assert!(portrait[0].1.item.picture.offset_x.value <= 0.18);
}

#[test]
fn narrower_canvas_compacts_only_separate_rows() {
    let p: Profile = serde_json::from_str(r#"{"roles":[{"x":0.5,"y":0.7,"count":30}]}"#).unwrap();
    let mut a = Item::new(
        "t1".parse().unwrap(),
        Tick::ZERO,
        TickDur::from_millis(900).unwrap().to_len().unwrap(),
        Content::Title(Title::default()),
    );
    a.picture.offset_x.value = -0.25;
    let mut b = a.clone();
    b.picture.offset_x.value = 0.25;
    for (y, expected) in [(0.1, 0.16), (0., 0.5)] {
        b.picture.offset_y.value = y;
        let cues = [("c1".parse().unwrap(), &a), ("c2".parse().unwrap(), &b)];
        let poses = placement::positions(&cues, placement::Anchors::observed(&p), 1., |_| true);
        let dx = poses[1].1.item.picture.offset_x.value - poses[0].1.item.picture.offset_x.value;
        assert!((dx - expected).abs() < 1e-6);
    }
}

#[test]
fn progressive_lines_follow_speech_order_and_keep_the_shared_end() {
    let p: Profile = serde_json::from_str(r#"{"roles":[{"x":0.49,"y":0.67,"count":10}]}"#).unwrap();
    let make = |ms: i64, y: f64| {
        let mut item = Item::new(
            "t1".parse().unwrap(),
            Tick::ZERO + TickDur::from_millis(ms).unwrap(),
            TickDur::from_millis(2000 - ms).unwrap().to_len().unwrap(),
            Content::Title(Title::default()),
        );
        item.picture.offset_y.value = y;
        item
    };
    let (a, b, c) = (make(0, 0.12), make(550, 0.21), make(1160, 0.15));
    let cues = [
        ("c1".parse().unwrap(), &a),
        ("c2".parse().unwrap(), &b),
        ("c3".parse().unwrap(), &c),
    ];
    let poses = placement::positions(&cues, placement::Anchors::observed(&p), 9. / 16., |_| true);
    assert!(
        poses.windows(2).all(
            |p| p[0].1.item.picture.offset_y.value + 0.065 < p[1].1.item.picture.offset_y.value
        )
    );
    for ((_, original), (_, pose)) in cues.iter().zip(poses) {
        assert_eq!(
            (pose.item.start, pose.item.end()),
            (original.start, original.end())
        );
    }
}

// Native documents and reports, no installed KaiPai packages or live projects.
use serde_json::{Value, json};

fn draft(path: &Path) -> Value {
    json!({
        "format":"actionstudio.kpfTimeline","type":"kpfTimelineDraft","schemaVersion":2,
        "timeline":{
            "timelineVersion":3, "size":{"width":1920,"height":1080},
            "medias":[{"startTime":0,"endTime":3000,"resource":{
                "assetPath":path,"durationMs":3000,"width":1920,"height":1080
            }}]
        }
    })
}

fn sample(path: &Path, text: &str) -> Value {
    let mut data = draft(path);
    data["timeline"]["bubbles"] = json!([{"type":4,"startTime":0,"endTime":1200,
        "bubbleFormula":{"textPieceFormulas":[{"text":text}]}}]);
    data
}

fn import(data: &Value) -> Document<Model> {
    concat_import::kaipai::plan(data, |_| None)
        .unwrap()
        .document
}

fn edit(doc: &Document<Model>, change: impl FnOnce(&mut Draft<Model>)) -> Document<Model> {
    let mut d = doc.begin("Edit", Origin(0));
    change(&mut d);
    d.commit().unwrap().into_document()
}

fn shown(doc: &Model) -> impl Iterator<Item = (ItemId, &Item)> {
    rows(doc, doc.view.showing.unwrap())
}

fn words(doc: &Model) -> Vec<&str> {
    shown(doc)
        .filter_map(|(_, i)| match &i.content {
            Content::Title(t) => Some(t.content.as_str()),
            _ => None,
        })
        .collect()
}

fn publish(data: &Value, dir: &Path, style: usize) -> Document<Model> {
    let mut plan = concat_import::kaipai::plan(data, |_| None).unwrap();
    plan.report["template"] = json!(STYLES[style].0);
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("kaipai-import.json"), plan.report.to_string()).unwrap();
    fs::write(
        dir.join("project.concat"),
        concat_doc::file::write(&plan.document),
    )
    .unwrap();
    plan.document
}

fn prepare(doc: &Document<Model>, root: &Path, style: usize) -> Plan {
    plan(doc, root, Some(style), &HashSet::new()).unwrap()
}

#[test]
fn legacy_headings_move_only_when_visible_text_overlaps_a_clean_opening() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let path = root.join("clip.mp4");
    let raw = import(&draft(&path));
    let mut data = sample(&path, "Speech");
    let bubbles = data["timeline"]["bubbles"].as_array_mut().unwrap();
    bubbles.push(
        json!({"type":3,"startTime":0,"endTime":900,"bubbleFormula":{
        "relativeCenterY":0.25,"textPieceFormulas":[{"text":"Heading\nSecond line"}]}}),
    );
    bubbles.push(
        json!({"type":12,"startTime":0,"endTime":900,"bubbleFormula":{
        "relativeCenterY":0.33,"textPieceFormulas":[{"text":"Card"}]}}),
    );
    let heading = |doc: &Model| {
        let (_, i) = shown(doc)
            .find(|(_, i)| matches!(&i.content, Content::Title(t) if t.content.contains('\n')))
            .unwrap();
        (i.picture.clone(), i.content.clone())
    };
    for style in [0, 1] {
        let dir = root.join(STYLES[style].2);
        let reference = publish(&data, &dir, style);
        let expected = heading(&reference);
        let copy = apply(&raw, prepare(&raw, root, style));
        assert!(heading(&copy).0.offset_y.value < expected.0.offset_y.value);
        let original = apply(&reference, prepare(&reference, root, style));
        assert_eq!(heading(&original), expected);
        for (field, value) in [
            ("alpha", 0.),
            ("relativeCenterY", 0.8),
            ("relativeCenterX", 0.9),
        ] {
            let mut other = data.clone();
            other["timeline"]["bubbles"][2]["bubbleFormula"][field] = json!(value);
            publish(&other, &dir, style);
            assert_eq!(heading(&apply(&raw, prepare(&raw, root, style))), expected);
        }
        let mut later = data.clone();
        later["timeline"]["bubbles"][1]["startTime"] = json!(100);
        publish(&later, &dir, style);
        assert_eq!(heading(&apply(&raw, prepare(&raw, root, style))), expected);
        publish(&data, &root.join("开拍配方").join(STYLES[style].0), style);
        assert_eq!(heading(&apply(&raw, prepare(&raw, root, style))), expected);
    }
}

#[test]
fn only_the_last_fractional_millisecond_can_be_absent() {
    let ms = concat_doc::TICKS_PER_SECOND / 1000;
    let len = concat_doc::TickLen::new(3 * ms + ms / 2).unwrap();
    assert!(covers_take(Tick::new(len.get()), len));
    assert!(covers_take(Tick::new(3 * ms), len));
    for t in [2 * ms, 3 * ms - 1, 3 * ms + 1, len.get() + 1] {
        assert!(!covers_take(Tick::new(t), len));
    }
}

#[test]
fn other_pristine_sample_cannot_authorize_cuts_words_media_or_frame() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let path = root.join("movie.mp4");
    let raw = import(&draft(&path));
    let a = publish(&sample(&path, "Corrected"), &root.join(STYLES[0].2), 0);
    let b = sample(&path, "Wrong");
    let mut trimmed = b.clone();
    trimmed["timeline"]["medias"][0]["endTime"] = json!(2500);
    let mut square = b.clone();
    square["timeline"]["size"]["width"] = json!(1080);
    let other = sample(&root.join("other.mp4"), "Wrong");
    let in_bin = edit(&a, |d| {
        let file = d.mint().unwrap();
        d.media
            .insert(file, import(&other).media.iter().next().unwrap().1.clone())
            .unwrap();
    });
    let timing = |doc: &Model| {
        let (_, i) = shown(doc).next().unwrap();
        (i.content.clone(), i.start, i.len, i.offset)
    };
    for (source, target) in [
        (&a, &trimmed),
        (&a, &square),
        (&a, &other),
        (&in_bin, &other),
    ] {
        publish(target, &root.join(STYLES[1].2), 1);
        assert!(matches!(prepare(&raw, root, 1), Plan::Captions));
        let edit = prepare(source, root, 1);
        assert!(matches!(edit, Plan::Create(_, false, _)));
        let out = apply(source, edit);
        assert_eq!(timing(&out), timing(&a));
        assert_eq!(words(&out), ["Corrected"]);
    }
    publish(&b, &root.join(STYLES[1].2), 1);
    assert_eq!(words(&apply(&a, prepare(&a, root, 1))), ["Corrected"]);
    let first = apply(&raw, prepare(&raw, root, 0));
    let second = apply(&first, prepare(&first, root, 1));
    assert!(matches!(prepare(&second,root,0),Plan::Select(id) if Some(id) == first.view.showing));
}

#[test]
fn independent_titles_and_locked_captions_cannot_drive_packaging() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let path = root.join("video.mp4");
    let base = publish(&sample(&path, "Speech"), &root.join(STYLES[0].2), 0);
    let cue = shown(&base).find(|(_, i)| base.is_caption(i)).unwrap().0;
    let title = edit(&base, |d| {
        d.items.update(cue, |i| i.own_title = true).unwrap()
    });
    assert!(matches!(prepare(&title, root, 0), Plan::Captions));
    let mixed = edit(&title, |d| {
        let id = d.mint().unwrap();
        let mut second = base.items.get(cue).unwrap().as_ref().clone();
        second.start = Tick::ZERO + TickDur::from_millis(1500).unwrap();
        d.items.insert(id, second).unwrap();
    });
    let fitted = fitted_captions(&mixed, &Title::default());
    assert_eq!(fitted.len(), 1);
    assert!(matches!(
        plan(&mixed, root, Some(0), &HashSet::from([fitted[0].1])).unwrap(),
        Plan::Captions
    ));
    let out = apply(&mixed, prepare(&mixed, root, 0));
    let copy = shown(&out).find(|(_, i)| i.own_title).unwrap().1;
    let mut unchanged = mixed.items.get(cue).unwrap().as_ref().clone();
    unchanged.lane = copy.lane;
    assert_eq!(copy, &unchanged);
}

#[test]
fn optional_manifest_roundtrip_constrains_real_plans_before_reuse() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let dir = root.join(STYLES[0].2);
    let doc = publish(&sample(&root.join("take.mp4"), "Original"), &dir, 0);
    let path = dir.join("kaipai-manifest.json");
    for (input, exact) in [
        (include_str!("../manifest/minimal.json"), true),
        (include_str!("../manifest/full.json"), false),
    ] {
        fs::write(&path, input).unwrap();
        let edit = prepare(&doc, root, 0);
        assert!(matches!(edit,Plan::Create(_,flag,_) if flag == exact));
        let out = apply(&doc, edit);
        let mut m = Manifest::parse_str(input).unwrap();
        fs::write(&path, serde_json::to_vec(&m).unwrap()).unwrap();
        assert!(matches!(prepare(&out, root, 0), Plan::Select(_)));
        m.recipe_hash.push('2');
        fs::write(&path, serde_json::to_vec(&m).unwrap()).unwrap();
        assert!(matches!(prepare(&out, root, 0), Plan::Create(..)));
        if !exact {
            m.fallback.allow_static = false;
            fs::write(&path, serde_json::to_vec(&m).unwrap()).unwrap();
            assert!(plan(&out, root, Some(0), &HashSet::new()).is_err());
        }
    }
}

#[test]
fn effective_dependencies_preserve_edits_and_invalidate_same_size_replacements() {
    use std::io::{Seek, SeekFrom, Write};
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let media = root.join("take.mp4");
    fs::write(&media, vec![0; 1024 * 1024]).unwrap();
    let modified = media.metadata().unwrap().modified().unwrap();
    let replace_byte = |byte| {
        let mut file = fs::File::options().write(true).open(&media).unwrap();
        file.seek(SeekFrom::Start(256 * 1024)).unwrap();
        file.write_all(&[byte]).unwrap();
        file.set_modified(modified).unwrap();
        drop(file);
        assert_eq!(media.metadata().unwrap().modified().unwrap(), modified);
    };
    let raw = import(&draft(&media));
    let source = import(&sample(&media, "Speech"));
    let reference = sample(&media, "Sample");
    let folder = root.join(STYLES[0].2);
    publish(&reference, &folder, 0);
    let captioned = |doc: &Document<Model>| {
        caption_version(doc, root, &HashSet::new())
            .unwrap()
            .commit()
            .unwrap()
            .into_document()
    };
    let captions = captioned(&raw);
    let captions = apply(&captions, Plan::Select(raw.view.showing.unwrap()));
    let original = source.view.showing.unwrap();
    let lane = rows(&source, original).next().unwrap().1.lane;
    let packed = apply(&source, prepare(&source, root, 0));
    let selected = packed.view.showing.unwrap();
    let item = rows(&packed, selected).next().unwrap().0;
    let edited = edit(&packed, |d| {
        d.items
            .update(item, |i| i.name = "Hand edited".into())
            .unwrap()
    });
    let reopened = concat_doc::file::read(concat_doc::file::write(&edited).as_bytes())
        .unwrap()
        .document;
    assert!(matches!(prepare(&reopened,root,0), Plan::Select(id) if id == selected));
    assert!(matches!(
        plan(&reopened, root, Some(0), &HashSet::from([lane])).unwrap(),
        Plan::Create(..)
    ));
    replace_byte(1);
    assert!(matches!(prepare(&reopened, root, 0), Plan::Create(..)));
    replace_byte(0);
    assert!(matches!(prepare(&reopened,root,0), Plan::Select(id) if id == selected));
    let capture = root.join("开拍配方").join(STYLES[1].0);
    publish(&reference, &capture, 1);
    let captured = apply(&reopened, prepare(&reopened, root, 1));
    for (dir, style) in [(&folder, 0), (&capture, 1)] {
        let path = dir.join("project.concat");
        let old = fs::metadata(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, text.replace("Sample", "Change")).unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old.modified().unwrap())
            .unwrap();
        assert_eq!(fs::metadata(&path).unwrap().len(), old.len());
        assert!(matches!(prepare(&captured, root, style), Plan::Create(..)));
    }
    assert_eq!(words(&captioned(&captions)), ["Change"]);
    assert_eq!(captured.items.get(item).unwrap().name, "Hand edited");
}

#[test]
fn profile_reuses_across_cover_refresh_but_tracks_selected_auxiliary_audio() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let sound = root.join("fx.wav");
    fs::write(&sound, b"version1").unwrap();
    let movie = root.join("movie.mp4");
    let mut data = draft(&movie);
    data["timeline"]["musics"] =
        json!([{"startTime":0,"endTime":500,"musicFileName":sound,"durationMs":500}]);
    let aux = publish(&data, &root.join(STYLES[1].2), 1);
    let audio = |doc: &Model| {
        shown(doc)
            .find(|(_, i)| {
                i.media()
                    .any(|mid| doc.media.get(mid).unwrap().kind == MediaKind::Audio)
            })
            .map(|(id, _)| id)
    };
    let id = audio(&aux).unwrap();
    let raw = edit(&aux, |d| {
        d.items.remove(id).unwrap();
    });
    let mut profile = Profile {
        code: "SEC9876".into(),
        name: "Fixture".into(),
        beats: vec![[0, 500]],
        ..Default::default()
    };
    let style = profile.layout();
    let template_dir = root.join(STYLES[style].2);
    let base = publish(&sample(&movie, "Sample"), &template_dir, style);
    let base = edit(&base, |d| {
        let mid = d.mint().unwrap();
        let sound = aux
            .media
            .iter()
            .find(|(_, m)| m.kind == MediaKind::Audio)
            .unwrap()
            .1;
        d.media.insert(mid, sound.clone()).unwrap();
    });
    fs::write(
        template_dir.join("project.concat"),
        concat_doc::file::write(&base),
    )
    .unwrap();
    let palette = Palette {
        looks: vec![Title::default()],
        ..Default::default()
    };
    let plan_for = |doc: &Document<Model>, profile: &Profile| {
        plan_profile(doc, root, profile, &palette, &HashSet::new()).unwrap()
    };
    let result = apply(&raw, plan_for(&raw, &profile));
    assert!(audio(&result).is_some());
    profile.cover = "new.jpg".into();
    profile.stored = true;
    profile.candidate.push("unused".into());
    assert!(matches!(plan_for(&result, &profile), Plan::Select(_)));
    fs::write(&sound, b"version2").unwrap();
    assert!(matches!(plan_for(&result, &profile), Plan::Create(..)));
    fs::write(&sound, b"version1").unwrap();
    let updated = edit(&aux, |d| {
        d.items.update(id, |i| i.sound.volume.value = 0.2).unwrap()
    });
    let project = root.join(STYLES[1].2).join("project.concat");
    fs::write(project, concat_doc::file::write(&updated)).unwrap();
    assert!(matches!(plan_for(&result, &profile), Plan::Create(..)));
}

#[test]
fn published_capture_precedes_missing_presets_and_rejects_mismatched_pairs() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let src = root.join("source");
    fs::create_dir(&src).unwrap();
    let profile = Profile {
        code: "SEC9999".into(),
        name: "Test".into(),
        candidate: vec!["absent".into()],
        ..Default::default()
    };
    let source = import(&sample(&root.join("movie.mp4"), "Keep this"));
    let plan_for = |doc: &Document<Model>| {
        plan_profile(doc, root, &profile, &Palette::default(), &HashSet::new())
    };
    assert!(plan_for(&source).err().unwrap().is::<MissingPresets>());
    let mut data = sample(&src.join("offline.mp4"), "Caption");
    data["timeline"]["formulaModel"] = json!({"identifier":profile.code});
    fs::write(src.join("draft"), data.to_string()).unwrap();
    let folder = root.join("开拍配方");
    super::super::prepare(&src)
        .unwrap()
        .publish(folder.to_str().unwrap(), Some(&profile.code))
        .unwrap();
    let path = folder.join(&profile.code);
    let project = path.join("project.concat");
    let report_path = path.join("kaipai-import.json");
    let original = fs::read(&project).unwrap();
    let report: Value = serde_json::from_slice(&fs::read(&report_path).unwrap()).unwrap();
    assert_eq!(
        report["projectSha256"],
        format!("{:x}", Sha256::digest(&original))
    );
    let result = apply(&source, plan_for(&source).unwrap());
    assert!(
        matches!(plan_for(&result).unwrap(),Plan::Select(id) if Some(id) == result.view.showing)
    );
    for other in [&source, &result] {
        fs::write(&project, concat_doc::file::write(other)).unwrap();
        assert!(plan_for(&result).is_err());
    }
    fs::write(&project, original).unwrap();
    for key in ["id", "startMs", "lane"] {
        let mut bad = report.clone();
        bad["objects"][0]["items"][0][key] = serde_json::json!(777);
        fs::write(&report_path, bad.to_string()).unwrap();
        assert!(plan_for(&result).is_err());
    }
    let mut conflict = report.clone();
    conflict["objects"]
        .as_array_mut()
        .unwrap()
        .push(report["objects"][0].clone());
    fs::write(&report_path, conflict.to_string()).unwrap();
    assert!(plan_for(&result).is_err());
    fs::remove_file(&report_path).unwrap();
    assert!(plan_for(&result).is_err());
}

#[test]
fn adapted_layout_pins_manual_curves_and_overlapping_locked_lanes() {
    let tmp = tempfile::tempdir().unwrap();
    let data = sample(&tmp.path().join("take.mp4"), "Keep");
    let doc = publish(&data, &tmp.path().join(STYLES[0].2), 0);
    let (cue, item) = shown(&doc).find(|(_, i)| doc.is_caption(i)).unwrap();
    let lane = item.lane;
    for mode in ["offset", "curve", "lock"] {
        let mut locked = HashSet::new();
        let edited = edit(&doc, |d| {
            d.lanes
                .update(lane, |l| l.captions.as_mut().unwrap().offset_y = 0.21)
                .unwrap();
            d.items
                .update(cue, |i| {
                    i.picture.offset_y.value = 0.21;
                    if mode == "offset" {
                        i.picture.offset_x.value = 0.2;
                    }
                    if mode == "curve" {
                        i.picture.offset_y.keys.push(Key::linear(Tick::ZERO, 0.23));
                    }
                })
                .unwrap();
            if mode == "lock" {
                let other = adaptive::lane(d, doc.view.showing.unwrap(), true).unwrap();
                d.lanes
                    .update(other, |l| l.captions = Some(CaptionLook::default()))
                    .unwrap();
                let mut copy = item.clone();
                copy.lane = other;
                copy.picture.offset_y.value = 0.22;
                copy.name = "Locked".into();
                let new = d.mint().unwrap();
                d.items.insert(new, copy).unwrap();
                locked.insert(other);
            }
        });
        let mut recipe = Recipe::load(tmp.path(), 0).unwrap();
        let profile: Profile =
            serde_json::from_value(json!({"roles":[{"x":0.75, "y":0.64, "count":5}]})).unwrap();
        recipe.anchors = placement::Anchors::observed(&profile);
        let seq = doc.view.showing.unwrap();
        let mut draft = edited.begin("adaptive", Origin(0));
        let ids = shown(&edited).map(|(id, _)| (id, id)).collect();
        adaptive::arrange(&mut draft, &edited, seq, seq, &recipe, 0, &ids, &locked).unwrap();
        let result = draft.commit().unwrap().into_document();
        let before = edited.items.get(cue).unwrap();
        let after = result.items.get(cue).unwrap();
        assert_eq!(after.picture.offset_x, before.picture.offset_x);
        assert_eq!(after.picture.offset_y, before.picture.offset_y);
        if mode == "lock" {
            let (id, frozen) = shown(&edited).find(|(_, i)| i.name == "Locked").unwrap();
            assert_eq!(result.items.get(id).unwrap().as_ref(), frozen);
            assert!(matches!(&after.content, Content::Title(t) if t.font_size <= 0.012));
        }
    }
}

#[test]
fn trim_pack_extend_and_reopen_restores_hidden_words_on_new_lanes() {
    use concat_doc::commands::{Command, Cue, Edge, made};
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("take.mp4");
    publish(
        &sample(&path, "Reference"),
        &tmp.path().join(STYLES[0].2),
        0,
    );
    let raw = import(&draft(&path));
    let clip = shown(&raw).next().unwrap().0;
    let cue = |start, text: &str| Cue {
        start: Tick::ZERO + TickDur::from_millis(start).unwrap(),
        len: TickDur::from_millis(750).unwrap().to_len().unwrap(),
        words: text.to_owned(),
        heard: Some(clip),
        times: vec![TimedWord {
            start: 0.,
            end: 0.5,
            from: 0,
            to: 4,
            keyword: false,
        }],
    };
    let doc = made(
        &raw,
        &Command::PlaceCaptions {
            cues: vec![cue(0, "Live"), cue(2000, "Kept")],
            lane: None,
            look: CaptionLook::default(),
        },
    )
    .unwrap()
    .0;
    let trim = |source: &Document<Model>, item, ms| {
        made(
            source,
            &Command::TrimClip {
                item,
                edge: Edge::Tail,
                delta: TickDur::from_millis(ms).unwrap(),
                ripple: false,
            },
        )
        .unwrap()
        .0
    };
    let cut = trim(&doc, clip, -1500);
    let hidden = &cut.items.get(clip).unwrap().unheard[0];
    let packed = apply(&cut, prepare(&cut, tmp.path(), 0));
    let (copied, source) = shown(&packed).find(|(_, i)| !i.unheard.is_empty()).unwrap();
    let lane = source.unheard[0].lane;
    assert_ne!(lane, hidden.lane);
    assert_eq!(source.unheard[0].heard.unwrap().clip, copied);
    let extended = trim(&packed, copied, 1500);
    let reopened = concat_doc::file::read(concat_doc::file::write(&extended).as_bytes())
        .unwrap()
        .document;
    let restored = shown(&reopened)
        .find(|(_, i)| i.content == hidden.content)
        .unwrap()
        .1;
    assert_eq!(
        (restored.lane, restored.start, restored.len),
        (lane, hidden.start, hidden.len)
    );
    assert_eq!(restored.heard.unwrap().clip, copied);
    assert_eq!(
        reopened.items.get(clip).unwrap().unheard,
        std::slice::from_ref(hidden)
    );
}

#[test]
fn camera_requires_applied_motion_and_leaves_the_overlay_untouched() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("take.mp4");
    let base = import(&sample(&path, "My Caption"));
    let source = edit(&base, |d| {
        let mut overlay = shown(&base)
            .find(|(_, i)| matches!(i.content, Content::Media(_)))
            .unwrap()
            .1
            .clone();
        overlay.lane = adaptive::lane(d, base.view.showing.unwrap(), true).unwrap();
        overlay.name = "Overlay".into();
        let id = d.mint().unwrap();
        d.items.insert(id, overlay).unwrap();
    });
    for (id, enabled, keys) in [
        (None, true, 0),
        (Some(604000562), false, 0),
        (Some(604049527), true, 0),
        (Some(999999999), true, 0),
        (Some(604000562), true, 4),
    ] {
        let mut data = sample(&path, "Reference");
        if let Some(scene) = id {
            data["timeline"]["scenes"] =
                json!([{"sceneId":scene, "clipEnabled":enabled, "startTime":0, "endTime":1200}]);
        }
        publish(&data, &tmp.path().join(STYLES[0].2), 0);
        let result = apply(&source, prepare(&source, tmp.path(), 0));
        for (_, item) in shown(&result).filter(|(_, i)| matches!(i.content, Content::Media(_))) {
            let count = if item.name == "Overlay" { 0 } else { keys };
            assert_eq!(item.picture.scale.keys.len(), count, "{id:?} {enabled}");
            if count > 0 {
                assert_eq!(item.picture.scale.keys[0].at, item.offset);
            }
        }
    }
}

#[test]
fn structured_slots_preserve_ids_across_missing_candidates_and_language_changes() {
    let mut p: Profile = serde_json::from_value(json!({
        "code":"SEC10000", "name":"双语", "candidate":["111", "222", "333"],
        "roles":[
            {"stm":"STM1","slot":"caption","orientation":"portrait","materialId":"444","count":40},
            {"stm":"STM2","slot":"title","materialId":"222","count":1},
            {"stm":"STM3","slot":"emphasis","materialId":"333","count":20},
            {"stm":"STM4","slot":"caption","orientation":"landscape","materialId":"111","count":15}
        ]
    }))
    .unwrap();
    assert!(super::super::manifest::valid_template_code(&p.code));
    let palette = Palette {
        material_ids: vec!["333".into(), "222".into(), "444".into()],
        looks: ["emphasis", "title", "portrait"]
            .map(|name| Title {
                content: name.into(),
                ..Default::default()
            })
            .into(),
        ..Default::default()
    };
    let mut frame = Frame::hd();
    assert!(p.caption_material().is_none());
    let landscape = p.for_frame(&frame);
    assert_eq!(landscape.caption_material(), Some("111"));
    let names = |profile: &Profile| {
        profile
            .presets(&palette)
            .map(|t| t.map(|t| t.content.as_str()))
    };
    assert_eq!(names(&landscape), [None, Some("title"), Some("emphasis")]);
    p.roles.reverse();
    p.candidate.reverse();
    p.name = "Localised".into();
    let other = p.for_frame(&frame);
    assert_eq!(names(&other), names(&landscape));
    assert_eq!(other.layout(), landscape.layout());
    assert_eq!(other.accent(&palette), landscape.accent(&palette));
    std::mem::swap(&mut frame.width, &mut frame.height);
    assert_eq!(names(&p.for_frame(&frame))[0], Some("portrait"));
}

#[test]
fn offline_media_and_conflicting_fonts_do_not_count_as_verified() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("source.mp4");
    let source = publish(&sample(&path, "Text"), &tmp.path().join(STYLES[0].2), 0);
    assert!(matches!(
        prepare(&source, tmp.path(), 0),
        Plan::Create(_, true, 1)
    ));
    fs::write(path, b"fixture").unwrap();
    assert!(matches!(
        prepare(&source, tmp.path(), 0),
        Plan::Create(_, true, 0)
    ));
    let font = |name: &str| Font {
        family: "Same family".into(),
        path: tmp.path().join(name).to_string_lossy().into_owned(),
    };
    let a = font("a.ttf");
    let b = font("b.ttf");
    assert!(font_source(&a, std::slice::from_ref(&a)).is_none());
    fs::write(&a.path, b"original").unwrap();
    fs::write(&b.path, b"replacement").unwrap();
    assert!(font_source(&a, std::slice::from_ref(&a)).is_some());
    assert!(font_source(&b, std::slice::from_ref(&a)).is_none());
    let faces = [a.clone(), b.clone()];
    assert_eq!(font_source(&b, &faces), Some(PathBuf::from(&b.path)));
    let copy = tmp.path().join("mirror.ttf");
    fs::copy(&a.path, &copy).unwrap();
    assert!(same_font_file(Path::new(&a.path), &copy).unwrap());
    fs::write(&copy, b"modified").unwrap();
    assert!(!same_font_file(Path::new(&a.path), &copy).unwrap());
}

#[test]
fn only_imported_sounds_end_at_picture_unless_a_tail_is_declared() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join(STYLES[0].2);
    let sound = tmp.path().join("fx.wav");
    fs::write(&sound, b"audio").unwrap();
    let mut data = sample(&tmp.path().join("movie.mp4"), "Caption");
    data["timeline"]["musics"] =
        json!([{"startTime":0,"endTime":500,"musicFileName":sound,"durationMs":500}]);
    let original = publish(&data, &folder, 0);
    let mut recipe = Recipe::load(tmp.path(), 0).unwrap();
    let audio = shown(&original)
        .find(|(id, _)| recipe.roles[&id.to_string()] == "audio")
        .unwrap()
        .0;
    let end = Tick::ZERO + TickDur::from_millis(3000).unwrap();
    for (offset, tail, expected) in [
        (-1, false, Some(1)),
        (0, false, None),
        (1, false, None),
        (0, true, Some(TickDur::from_millis(500).unwrap().get())),
    ] {
        recipe.doc = edit(&original, |d| {
            d.items
                .update(audio, |i| i.start = end + TickDur::new(offset))
                .unwrap()
        });
        if tail {
            let mut m = Manifest::parse_str(include_str!("../manifest/full.json")).unwrap();
            m.audio[0].kind = "tail".into();
            m.audio[0].start_ms = 3000;
            m.audio[0].end_ms = 3500;
            recipe.manifest = Some(m);
        }
        for template in [true, false] {
            let mut draft = recipe.doc.begin("Copy", Origin(0));
            let seq = draft.mint().unwrap();
            draft
                .sequences
                .insert(seq, Sequence::new("Copy", Frame::hd()))
                .unwrap();
            let ids = copy_layers(
                &mut draft,
                &recipe.doc,
                recipe.seq,
                seq,
                template.then_some(&recipe),
            )
            .unwrap();
            let result = draft.commit().unwrap().into_document();
            let duration = ids
                .get(&audio)
                .map(|&id| result.items.get(id).unwrap().len.get());
            assert_eq!(
                duration,
                if template {
                    expected
                } else {
                    Some(TickDur::from_millis(500).unwrap().get())
                }
            );
        }
    }
}
