// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

fn fixture() -> Value {
    let original = json!({"materialLibraryID":"movie","startTime":0,"endTime":65944,
        "resource":{"assetPath":"movie.mp4","durationMs":65944,"selectedTimeRange":{"startMs":0,"durationMs":65944}},
        "mediaClipStartTimeMs":0});
    let mut first = original.clone();
    first["endTime"] = json!(7373);
    let mut second = original.clone();
    second["startTime"] = json!(7373);
    json!({"format":"actionstudio.kpfTimeline","type":"kpfTimelineDraft","schemaVersion":2,
        "timeline":{"timelineVersion":3,"size":{"width":1918.9798,"height":1080},
        "originalMediaItems":[original],"medias":[first,second]}})
}

#[test]
fn split_continues_at_exact_millisecond() {
    let plan = plan(&fixture(), |_| None).unwrap();
    assert_eq!(plan.report["objects"][1]["sourceInMs"], 7373);
    assert_eq!(plan.document.media.len(), 1);
    assert_eq!(plan.frame.width.get(), 1918);
    assert_eq!(ms(7373).unwrap(), 7373 * 705600);
    assert_eq!(plan.report["durationMs"], 65944);
}

#[test]
fn intentional_replay_and_explicit_in_are_preserved() {
    let mut v = fixture();
    v["timeline"]["medias"][1]["isCopy"] = json!(true);
    let replay = plan(&v, |_| None).unwrap();
    assert_eq!(replay.report["objects"][1]["sourceInMs"], 0);
    v["timeline"]["medias"][1]["mediaClipStartTimeMs"] = json!(31);
    assert_eq!(
        plan(&v, |_| None).unwrap().report["objects"][1]["sourceInMs"],
        31
    );
    v["timeline"]["medias"][1]["resource"]["selectedTimeRange"]["startMs"] = json!(22);
    assert!(plan(&v, |_| None).is_err());
}

#[test]
fn preserves_uncovered_parents_and_overlapping_child_text() {
    let mut v = fixture();
    let piece = |id: &str, kind: u32| {
        json!({"itemId":id,"type":kind,"startTime":500,"endTime":1200,
        "bubbleFormula":{"textPieceFormulas":[{"text":"今天嗯"}]}})
    };
    let mut child = piece("child", 9);
    child["bubbleMapIDs"] = json!(["parent"]);
    v["timeline"]["bubbles"] = json!([piece("parent", 4), child, piece("standalone", 4)]);
    let result = plan(&v, |_| None).unwrap();
    assert_eq!(result.report["objects"][2]["status"], "parent-only");
    assert_eq!(result.report["objects"][4]["status"], "editable-static");
    assert_eq!(result.document.items.len(), 4);
    assert_ne!(
        result.report["objects"][3]["items"][0]["lane"],
        result.report["objects"][4]["items"][0]["lane"]
    );
}

#[test]
fn audio_tail_and_shorter_decoded_loop() {
    let mut v = fixture();
    v["timeline"]["musics"] = json!([{"startTime":0,"endTime":66878,"isLoop":true,"musicFileName":"loop.mp3","originalDuration":38928}]);
    let result = plan(&v, |path| {
        (path == "loop.mp3").then(|| Media {
            kind: MediaKind::Audio,
            name: path.into(),
            path: path.into(),
            has_sound: true,
            length: TickLen::new(ms(38893).unwrap()),
            ..Media::default()
        })
    })
    .unwrap();
    assert_eq!(result.report["durationMs"], 66878);
    assert_eq!(result.report["objects"][2]["items"][1]["startMs"], 38893);
    assert_eq!(result.report["objects"][2]["items"][1]["endMs"], 66878);
    v["timeline"]["musics"][0]["originalDuration"] = json!(0);
    assert!(plan(&v, |_| None).is_err());
}

#[test]
fn bad_version_or_interval_fails_closed() {
    let mut v = fixture();
    v["schemaVersion"] = json!(7);
    assert!(plan(&v, |_| panic!("must not probe")).is_err());
    let mut v = fixture();
    v["timeline"]["medias"][1]["endTime"] = json!(7373);
    assert!(plan(&v, |_| None).is_err());
}

#[test]
fn hidden_child_does_not_erase_the_sentence() {
    let mut v = fixture();
    v["timeline"]["bubbles"] = json!([
        {"type":4,"itemId":"p","startTime":0,"endTime":900,
          "bubbleFormula":{"textPieceFormulas":[{"text":"保留原句"}]}},
        {"type":9,"itemId":"child","bubbleMapIDs":["p"],"startTime":0,"endTime":900,
          "bubbleFormula":{"textPieceFormulas":[{"text":"隐藏","isVisible":false}]}}
    ]);
    let result = plan(&v, |_| None).unwrap();
    assert_eq!(result.report["objects"][2]["status"], "editable-static");
    assert_eq!(result.document.items.len(), 3);
}

#[test]
fn off_center_positions_and_transition_reference_survive_a_portrait_import() {
    let mut v = fixture();
    v["timeline"]["size"] = json!({"width":1080,"height":1920});
    v["timeline"]["medias"][0]["edit"] = json!({
        "ratioCenterX":0.25, "ratioCenterY":0.75, "centerYFromBottom":true
    });
    v["timeline"]["medias"][0]["transition"] = json!({"subCategoryIDString":"603000300"});
    v["timeline"]["bubbles"] = json!([{"type":9,"startTime":0,"endTime":800,
        "bubbleFormula":{"relativeCenterX":0.75,"relativeCenterY":0.625,
            "textPieceFormulas":[{"text":"左"},{"text":"右"}]}}]);
    let result = plan(&v, |_| None).unwrap();
    assert_eq!(result.report["objects"][0]["transitionRef"], "603000300");
    let items = &result.document.items;
    let video = items
        .iter()
        .find(|(_, i)| matches!(i.content, Content::Media(_)) && i.start == Tick::ZERO)
        .unwrap()
        .1;
    assert_eq!(video.picture.offset_x.value, -0.25);
    assert_eq!(video.picture.offset_y.value, -0.25);
    let captions: Vec<_> = items
        .iter()
        .filter(|(_, i)| matches!(i.content, Content::Title(_)))
        .collect();
    assert_eq!(captions.len(), 2);
    assert_ne!(captions[0].1.lane, captions[1].1.lane);
    for (_, item) in captions {
        assert_eq!(item.picture.offset_x.value, 0.25);
        assert!(item.picture.offset_y.value > 0.);
    }
}

#[test]
fn constant_speed_is_native_but_unmapped_retiming_is_rejected() {
    let mut v = fixture();
    let clips = &mut v["timeline"]["medias"];
    clips[0]["speed"] = json!({"value":2.0});
    clips[1]["speed"] = json!({"value":0.5});
    let result = plan(&v, |_| None).unwrap();
    for (_, item) in result.document.items.iter() {
        let Content::Media(cut) = &item.content else {
            panic!("expected media")
        };
        let concat_doc::model::TimeMap::Linear { speed, .. } = cut.time else {
            panic!("expected constant rate")
        };
        let expected = if item.start == Tick::ZERO { 2.0 } else { 0.5 };
        assert_eq!(Some(speed), commands::speed_from_decimal(expected));
    }
    v["timeline"]["medias"][0]["speed"]["curveSpeedValues"] = json!([1.0, 2.0]);
    assert!(plan(&v, |_| None).is_err());
}

#[test]
fn filter_mix_transition_falls_back_to_an_editable_hard_cut() {
    let mut v = fixture();
    v["timeline"]["medias"][0]["transition"] =
        json!({"subCategoryIDString":"603000300","eatDuration":1000});
    let result = plan(&v, |_| None).unwrap();
    assert!(
        result
            .document
            .items
            .iter()
            .all(|(_, i)| i.cut_in.is_none())
    );
    assert_eq!(
        result.report["objects"][0]["transition"]["fallback"],
        "hard-cut"
    );
}

#[test]
fn foreground_merges_overlapping_titles_then_splits_at_the_source_cut() {
    let mut v = fixture();
    let title = |at, end| {
        json!({"type":1,"startTime":at,"endTime":end,"isBehindHuman":true,
        "bubbleFormula":{"textPieceFormulas":[{"text":"口播"}]}})
    };
    v["timeline"]["bubbles"] = json!([title(7000, 7600), title(7200, 7900)]);
    v["timeline"]["scenes"] = json!([{"sceneId":604000528,"startTime":6900,"endTime":8000}]);
    let result = plan(&v, |path| {
        Some(Media {
            path: path.into(),
            name: "V".into(),
            kind: MediaKind::Video,
            size: concat_doc::model::Size::new(1080, 1920),
            has_sound: true,
            ..Default::default()
        })
    })
    .unwrap();
    let objects = result.report["objects"].as_array().unwrap();
    let lane = |index: usize| objects[index]["items"][0]["lane"].as_u64().unwrap();
    let scene = objects.iter().position(|r| r["kind"] == "scenes").unwrap();
    let foreground = objects
        .iter()
        .position(|r| r["kind"] == "foreground")
        .unwrap();
    assert!(lane(scene) < lane(2) && lane(2) < lane(foreground));
    let mut cuts = vec![];
    for (_, i) in result
        .document
        .items
        .iter()
        .filter(|(_, i)| i.picture.cutout.is_some())
    {
        assert!(i.sound.muted && i.picture.background.is_none());
        let Content::Media(c) = &i.content else {
            panic!()
        };
        let concat_doc::model::TimeMap::Linear { src_in, .. } = c.time else {
            panic!()
        };
        assert_eq!(src_in, i.start);
        cuts.push((i.start.get(), i.len.get()));
    }
    cuts.sort();
    assert_eq!(
        cuts,
        [
            (ms(7000).unwrap(), ms(373).unwrap()),
            (ms(7373).unwrap(), ms(527).unwrap())
        ]
    );
}

#[test]
fn rays_reuse_local_poses_and_stop_at_the_exact_end() {
    let mut v = fixture();
    v["timeline"]["bubbles"] = json!([{"type":2,"materialID":"606010088160","startTime":200,"endTime":720,
        "bubbleFormula":{"relativeCenterX":0.25,"relativeCenterY":0.625}}]);
    let missing = plan(&v, |_| None).unwrap();
    assert_eq!(missing.document.items.len(), 2);
    let result = plan_with_assets(
        &v,
        |path| {
            path.ends_with(".png").then(|| Media {
                name: path.into(),
                path: path.into(),
                kind: MediaKind::Image,
                ..Default::default()
            })
        },
        |_| None,
        |id, path| {
            if id == 606010088160 {
                Some(path.into())
            } else {
                None
            }
        },
    )
    .unwrap();
    let frames = &result.report["objects"][2]["items"];
    assert_eq!(frames.as_array().unwrap().len(), 3);
    assert_eq!(frames[1]["startMs"], 450);
    assert_eq!(frames[2]["startMs"], 700);
    assert_eq!(frames[2]["endMs"], 720);
    assert_eq!(result.document.media.len(), 3);
    for (_, i) in result
        .document
        .items
        .iter()
        .filter(|(_, i)| i.name.contains("光芒"))
    {
        assert_eq!(i.picture.offset_x.value, -0.25);
        assert_eq!(i.picture.offset_y.value, 0.125);
    }
}

#[test]
fn scene_fallbacks_are_editable_masks_and_unknown_scenes_stay_out() {
    let mut v = fixture();
    v["timeline"]["scenes"] = json!([
        {"sceneId":604000528,"startTime":500,"endTime":700},
        {"sceneId":"604000627","startTime":1000,"endTime":2000},
        {"sceneId":42,"startTime":500,"endTime":2000},
        {"sceneId":604000528,"startTime":10,"endTime":500,"clipEnabled":false}
    ]);
    let result = plan(&v, |_| None).unwrap();
    assert_eq!(result.document.items.len(), 4);
    assert_eq!(
        result
            .document
            .items
            .iter()
            .filter(|(_, i)| !i.masks.is_empty())
            .count(),
        2
    );
    assert_eq!(result.report["objects"][4]["status"], "not-rendered");
    assert_eq!(result.report["objects"][5]["status"], "disabled");
}

#[test]
fn audit_records_keep_capability_resolution_for_known_and_unknown_packages() {
    let mut v = fixture();
    v["timeline"]["scenes"] = json!([
        {"sceneId":604000528,"startTime":500,"endTime":700},
        {"sceneId":42,"startTime":1000,"endTime":1200}
    ]);
    let result = plan(&v, |_| None).unwrap();
    let objects = result.report["objects"].as_array().unwrap();
    let known = objects
        .iter()
        .find(|object| object["capability"]["packageId"] == 604000528)
        .unwrap();
    assert_eq!(known["capability"]["fidelity"], "native-approx");
    assert_eq!(known["capability"]["known"], true);
    let unknown = objects
        .iter()
        .find(|object| object["capability"]["packageId"] == 42)
        .unwrap();
    assert_eq!(unknown["capability"]["fidelity"], "unsupported");
    assert_eq!(unknown["capability"]["known"], false);
    assert!(
        result.report["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| warning == "Unknown package capability kept unsupported")
    );
}

#[test]
fn canvas_chooses_orientation_and_camera_motion_crosses_the_cut() {
    let mut v = fixture();
    v["timeline"]["size"] = json!({"width":1080,"height":1920});
    for clip in v["timeline"]["medias"].as_array_mut().unwrap() {
        clip["edit"] = json!({"canvasItem":{"canvasType":4,"material":{"materialID":"613123456"}}});
    }
    v["timeline"]["scenes"] = json!([{"sceneId":"604000600","startTime":6873,"endTime":7873}]);
    let mut probes = 0;
    let result = plan_with_assets(
        &v,
        |path| {
            path.ends_with(".png").then(|| Media {
                path: path.into(),
                name: "grid".into(),
                kind: MediaKind::Image,
                size: concat_doc::model::Size::new(1080, 1920),
                ..Default::default()
            })
        },
        |_| None,
        |id, path| {
            if id == 613123456 {
                assert_eq!(path, "mvar/res/916/916_00000.png");
                probes += 1;
                Some(path.into())
            } else {
                None
            }
        },
    )
    .unwrap();
    assert_eq!(probes, 1);
    let canvas = &result.report["objects"][2];
    assert_eq!(canvas["capability"]["known"], false);
    assert_eq!(canvas["capability"]["packageId"], 613123456);
    assert_eq!(canvas["texture"], "local-first-frame");
    assert_eq!(result.document.media.len(), 2);
    let mut boundary = vec![];
    for (_, i) in result.document.items.iter() {
        for key in &i.picture.scale.keys {
            if key.at.get() + i.start.get() == ms(7373).unwrap() {
                boundary.push(key.value);
            }
        }
    }
    assert_eq!(boundary, vec![0.925, 0.925]);
}

#[test]
fn tracked_aperture_blurs_only_a_muted_copy_in_source_time() {
    struct Local;
    impl Resources for Local {
        fn track(&mut self, _: &Media, from: i64, len: i64) -> Vec<(i64, f64, f64)> {
            assert_eq!((from, len), (7500, 520));
            vec![
                (0, 0.4, 0.35),
                (100, 0.45, 0.35),
                (100, 0., 0.),
                (520, 0., 0.),
            ]
        }
    }
    let mut v = fixture();
    v["timeline"]["scenes"] = json!([{"sceneId":"604000627","startTime":7500,"endTime":8020}]);
    let p = plan_with_resources(
        &v,
        |path| {
            Some(Media {
                path: path.into(),
                name: "source".into(),
                kind: MediaKind::Video,
                size: concat_doc::model::Size::new(1080, 1920),
                ..Default::default()
            })
        },
        |_| None,
        |_, _| None,
        &mut Local,
    )
    .unwrap();
    let i = p
        .document
        .items
        .iter()
        .find(|(_, i)| !i.masks.is_empty())
        .unwrap()
        .1;
    assert!(i.sound.muted);
    assert_eq!(i.effects.len(), 2);
    assert_eq!(p.report["objects"][2]["faceSamples"], 2);
}

#[test]
fn only_explicit_auto_labels_reflow_and_disabled_transitions_stay_off() {
    let mut v = fixture();
    v["timeline"]["medias"][0]["transition"] =
        json!({"clipEnabled":false,"subCategoryIDString":"603000300","eatDuration":1000});
    let word = |auto: bool| {
        json!({"type":1,"needAutoAjustPosition":auto,"startTime":0,"endTime":1000,
        "bubbleFormula":{"relativeCenterX":0.2,"relativeCenterY":0.3,"textPieceFormulas":[{"text":"标题"}]}})
    };
    v["timeline"]["bubbles"] = json!([word(false), word(false), word(true)]);
    let p = plan(&v, |_| None).unwrap();
    let pos = |i: usize| p.report["objects"][i]["pieces"][0]["center"].clone();
    assert_eq!(pos(2), pos(3));
    assert_ne!(pos(2), pos(4));
    assert!(p.document.items.iter().all(|(_, i)| i.cut_in.is_none()));
}

#[test]
fn non_looping_effect_uses_only_the_available_window() {
    let mut v = fixture();
    v["timeline"]["musics"] = json!([{"startTime":120,"endTime":1080,"isLoop":false,"musicStartTime":100,"musicFileName":"short.mp3"}]);
    let result = plan(&v, |path| {
        (path == "short.mp3").then(|| Media {
            kind: MediaKind::Audio,
            name: path.into(),
            path: path.into(),
            has_sound: true,
            length: TickLen::new(ms(936).unwrap()),
            ..Media::default()
        })
    })
    .unwrap();
    let effect = result.report["objects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["kind"] == "audio")
        .unwrap();
    assert_eq!(effect["playableMs"], 836);
    assert_eq!(effect["items"][0]["endMs"], 956);
}

#[test]
fn split_zoom_and_non_overlapping_shake_preserve_cut_and_camera() {
    let mut v = fixture();
    v["timeline"]["medias"][0]["transition"] =
        json!({"subCategoryIDString":"603093539","eatDuration":0});
    v["timeline"]["scenes"] = json!([{"sceneId":"604000562","startTime":6373,"endTime":8373}]);
    let result = limited(&v, Budget::default()).unwrap();
    let cut = &result.report["objects"][0]["transition"];
    assert_eq!(
        (cut["outMs"].as_i64(), cut["inMs"].as_i64()),
        (Some(125), Some(167))
    );
    let encoded = concat_doc::file::write(&result.document);
    let reopened = concat_doc::file::read(encoded.as_bytes()).unwrap().document;
    assert_eq!(concat_doc::file::write(&reopened), encoded);
    let mut keys = 0;
    for (_, item) in reopened.items.iter() {
        let start = item.start.get() / ms(1).unwrap();
        let end = item.end().unwrap().get() / ms(1).unwrap();
        assert_source_window(item, start, end);
        keys += item.picture.scale.keys.len();
        if end <= 7248 || start >= 7540 {
            assert!(item.effects.is_empty());
            continue;
        }
        assert!(matches!((start, end), (7248, 7373) | (7373, 7540)));
        let blur = item.effects[0].known().unwrap();
        assert_eq!(blur.package, "concat.gaussian-blur");
        let radius = &blur.params["radius"].keys;
        keys += radius.len();
        assert!(radius.iter().all(|k| (1.0..=50.0).contains(&k.value)));
        let at = if start == 7373 {
            item.offset
        } else {
            item.window_end().unwrap()
        };
        assert!(radius.iter().any(|k| k.at == at && k.value == 50.));
        let scale = &item.picture.scale.keys;
        assert!(scale.iter().any(|k| k.at == at && k.value == 1.125));
    }
    assert_eq!(reopened.items.len(), 4);
    let run = |items, keys| {
        limited(
            &v,
            Budget {
                items,
                keys,
                ..Default::default()
            },
        )
    };
    assert!(run(4, keys).is_ok());
    assert!(run(3, keys).is_err());
    assert!(run(4, keys - 1).is_err());
}

fn assert_source_window(item: &Item, start: i64, end: i64) {
    let Content::Media(cut) = &item.content else {
        panic!("expected media")
    };
    let at = |tick| cut.time.source_of(tick).unwrap().get();
    assert_eq!(at(item.offset), ms(start).unwrap());
    assert_eq!(at(item.window_end().unwrap()), ms(end).unwrap());
}

#[test]
fn refused_and_offline_media_never_reach_the_tracker() {
    struct NoTracking;
    impl Resources for NoTracking {
        fn track(&mut self, _: &Media, _: i64, _: i64) -> Vec<(i64, f64, f64)> {
            panic!("unprobed media reached the tracker")
        }
    }
    let mut v = fixture();
    v["timeline"]["medias"][0]["resource"]["dimensions"] = json!({"width":1920,"height":1080});
    v["timeline"]["scenes"] = json!([{"sceneId":604000627,"startTime":100,"endTime":300}]);
    let run = |result: Result<Option<Media>, String>| {
        plan_checked(
            &v,
            |_| result.clone(),
            |_| None,
            |_, _| None,
            &mut NoTracking,
        )
    };
    assert_eq!(run(Err("denied".into())).err().as_deref(), Some("denied"));
    let offline = run(Ok(None)).unwrap();
    let file = offline.document.media.iter().next().unwrap().1;
    assert_eq!(file.path, "movie.mp4");
    assert!(file.size.is_some());
    assert_eq!(offline.report["objects"][2]["status"], "native-aperture");
}

fn limited(v: &Value, budget: Budget) -> Result<Plan, String> {
    plan_with_budget(v, |_| Ok(None), |_| None, |_, _| None, &mut (), budget)
}

#[test]
fn foreground_charges_each_intersection_and_report_before_expanding() {
    let mut v = fixture();
    let mut clip = v["timeline"]["medias"][0].clone();
    clip["itemId"] = json!("copy");
    clip["resource"]["dimensions"] = json!({"width":1920,"height":1080});
    v["timeline"]["medias"] = json!([clip, clip, clip]);
    let title = |start| {
        json!({"type":1,"startTime":start,"endTime":start+50,
        "isBehindHuman":true,"bubbleFormula":{"textPieceFormulas":[{"text":"test"}]}})
    };
    v["timeline"]["bubbles"] = json!([title(0), title(100), title(200), title(300)]);
    // 3 videos + 4 titles + 12 clones, two report links each plus four text rows.
    let run = |items, reports, copied_id_bytes| {
        let budget = Budget {
            items,
            reports,
            copied_id_bytes,
            ..Default::default()
        };
        limited(&v, budget)
    };
    assert_eq!(run(19, 42, 48).unwrap().document.items.len(), 19);
    assert!(run(18, 42, 48).is_err());
    assert!(run(19, 41, 48).is_err());
    assert!(run(19, 42, 47).is_err());
}

#[test]
fn explicit_rates_and_offsets_are_checked_before_native_mapping() {
    for (key, offset) in [
        ("musics", "musicStartTime"),
        ("medias", "mediaClipStartTimeMs"),
    ] {
        let mut v = fixture();
        v["timeline"]["medias"] = json!([]);
        v["timeline"][key] = json!([{"itemId":"test-source","startTime":0,"endTime":2000,
            "resource":{"assetPath":"movie.mp4","durationMs":60000},
            "musicFileName":"music.wav","originalDuration":60000, (offset):5000}]);
        for (value, end) in [(0.0625, 5125), (0.5, 6000), (2., 9000), (16., 37000)] {
            v["timeline"][key][0]["speed"] = json!({"value":value});
            let p = plan(&v, |_| None).unwrap();
            let item = p.document.items.iter().next().unwrap().1;
            assert_source_window(item, 5000, end);
        }
        let invalid = |draft: &Value| {
            let err = plan(draft, |_| None).err().unwrap();
            assert!(err.contains("test-source"), "{err}");
        };
        for value in [-1., 0., 0.06249, 16.00001, 20.] {
            v["timeline"][key][0]["speed"] = json!({"value":value});
            invalid(&v);
        }
        for bad in [
            json!({"value":"NaN"}),
            json!({"value":null}),
            json!({"curveSpeedValues":[1,"bad"]}),
        ] {
            v["timeline"][key][0]["speed"] = bad;
            invalid(&v);
        }
        v["timeline"][key][0]["speed"] = json!({"value":"1"});
        v["timeline"][key][0][offset] = json!("broken");
        invalid(&v);
    }
}

#[test]
fn consecutive_shakes_keep_adjacent_pushes_sound_and_one_caption() {
    let mut v = fixture();
    let mut clips = Vec::new();
    for (n, id) in [603000001, 603093539, 603093539, 603000001, 0]
        .into_iter()
        .enumerate()
    {
        clips.push(json!({"itemId":n,"startTime":1000*n,"endTime":1000*(n+1),
            "resource":{"assetPath":"movie.mp4","durationMs":60000},
            "mediaClipStartTimeMs":5000,"speed":{"value":2},"volume":{"originVolume":0.75},
            "transition":{"subCategoryIDString":id,"eatDuration":100}}));
    }
    v["timeline"]["medias"] = Value::Array(clips);
    v["timeline"]["bubbles"] = json!([{"type":9,"itemId":"caption","startTime":1800,"endTime":3200,
        "bubbleFormula":{"textPieceFormulas":[{"text":"still one caption"}]}}]);
    let p = plan(&v, |_| None).unwrap();
    let objects = &p.report["objects"];
    assert_eq!(objects[2]["items"].as_array().unwrap().len(), 3);
    assert_eq!(objects[5]["source"], "caption");
    assert_eq!(objects[5]["items"].as_array().unwrap().len(), 1);
    let mut pushes = Vec::new();
    for (_, i) in p.document.items.iter() {
        if !matches!(i.content, Content::Media(_)) {
            continue;
        }
        let at = i.start.get() / ms(1).unwrap();
        if let Some(push) = &i.cut_in {
            assert_eq!(push.effect.package, "concat.push");
            pushes.push(at);
        }
        assert!(!i.sound.muted && i.sound.volume.value == 0.75);
        let source = 5000 + 2 * (at % 1000);
        assert_source_window(i, source, source + 2 * i.len.get() / ms(1).unwrap());
    }
    pushes.sort_unstable();
    assert_eq!(pushes, [1000, 4000]);
}

fn local_media(path: &str) -> Option<Media> {
    Some(Media {
        path: path.into(),
        name: path.into(),
        kind: if path.ends_with(".png") {
            MediaKind::Image
        } else {
            MediaKind::Video
        },
        size: concat_doc::model::Size::new(1920, 1080),
        ..Default::default()
    })
}

#[test]
fn accents_follow_visible_label_layout_and_load_one_frame_on_demand() {
    let mut v = fixture();
    let label = json!({"type":5,"materialID":605126314,"startTime":0,"endTime":1000,
        "needAutoAjustPosition":true,"animation":{"openingAnimation":{"materialId":610045832,"duration":200}},
        "bubbleFormula":{"textPieceFormulas":[{"text":"不显示","isVisible":false},{"text":"自定义标题"}]}});
    let mut hidden = label.clone();
    hidden["bubbleFormula"]["textPieceFormulas"][1]["isVisible"] = json!(false);
    v["timeline"]["bubbles"] = json!([hidden]);
    let absent = plan_with_assets(
        &v,
        local_media,
        |_| None,
        |_, _| panic!("unexpected asset query"),
    )
    .unwrap();
    assert_eq!(absent.report["mediaCount"], 1);
    let mut another = label.clone();
    another["materialID"] = json!(0);
    another["materialId"] = json!("605126314");
    another["bubbleFormula"]["textPieceFormulas"][1]["text"] = json!("不同文案");
    v["timeline"]["bubbles"] = json!([label, another]);
    let missing = plan(&v, |_| None).unwrap();
    assert_eq!(
        missing.report["objects"][4]["reason"],
        "missing-or-invalid-underline"
    );
    let mut calls = 0;
    let p = plan_with_assets(
        &v,
        local_media,
        |_| None,
        |id, path| {
            assert_eq!(id, 605126314);
            calls += 1;
            Some(path.into())
        },
    )
    .unwrap();
    assert_eq!(calls, 1);
    assert_eq!(p.report["mediaCount"], 2);
    assert_eq!(p.report["objects"][2]["capability"]["known"], true);
    assert_eq!(p.report["objects"][4]["fallback"], "representative-frame");
    let accents: Vec<_> = p
        .document
        .items
        .iter()
        .filter(|(_, i)| i.name == "开拍下划线")
        .collect();
    assert_eq!(accents.len(), 2);
    assert_ne!(
        accents[0].1.picture.offset_y.value,
        accents[1].1.picture.offset_y.value
    );
    for (_, i) in accents {
        assert_eq!(i.picture.opacity.keys.len(), 2);
        assert_eq!(i.picture.scale.keys.len(), 2);
        assert_eq!(i.picture.offset_y.keys[1].value, i.picture.offset_y.value);
    }
}

#[test]
fn shared_media_limit_counts_only_new_resolved_paths() {
    let mut v = fixture();
    v["timeline"]["medias"][0]["edit"] =
        json!({"canvasItem":{"canvasType":4,"material":{"materialID":613123456}}});
    let run = |v: &Value, media, shared: bool| {
        plan_with_budget(
            v,
            |path| Ok(local_media(path)),
            |_| None,
            |id, path| {
                (id == 606010088160).then(|| {
                    if shared {
                        "same.png".into()
                    } else {
                        path.into()
                    }
                })
            },
            &mut (),
            Budget {
                media,
                ..Default::default()
            },
        )
    };
    let missing = run(&v, 1, false).unwrap();
    assert_eq!(missing.report["mediaCount"], 1);
    assert_eq!(
        missing.report["objects"][2]["reason"],
        "missing-local-texture"
    );
    v["timeline"]["bubbles"] =
        json!([{"type":2,"materialID":"606010088160","startTime":0,"endTime":500}]);
    assert_eq!(run(&v, 2, true).unwrap().report["mediaCount"], 2);
    assert_eq!(run(&v, 3, false).unwrap().report["mediaCount"], 3);
    assert!(
        run(&v, 2, false)
            .err()
            .unwrap()
            .contains("media references")
    );
}

#[test]
fn camera_overlap_is_deterministic_across_order_cuts_and_foreground() {
    for start in [6873, 7000] {
        let mut v = fixture();
        v["timeline"]["bubbles"] = json!([{"type":5,"startTime":6850,"endTime":7900,
            "isBehindHuman":true,"bubbleFormula":{"textPieceFormulas":[{"text":"甲"}]}}]);
        v["timeline"]["scenes"] = json!([
            {"sceneId":604000562,"startTime":6873,"endTime":7873,"layerIndex":5},
            {"sceneId":604000600,"startTime":start,"endTime":7873,"layerIndex":2}
        ]);
        for _ in 0..2 {
            let p = plan(&v, local_media).unwrap();
            let skipped = p.report["objects"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["status"] == "suppressed-overlap")
                .unwrap();
            assert!(skipped["appliedTo"].is_null());
            assert_eq!(skipped["material"], 604000600);
            let mut samples = 0;
            for (_, item) in p.document.items.iter() {
                for key in &item.picture.scale.keys {
                    if item.start.get() + key.at.get() == ms(7373).unwrap() {
                        assert_eq!(key.value, 1.125);
                        samples += 1;
                    }
                }
            }
            assert_eq!(samples, 4);
            v["timeline"]["scenes"].as_array_mut().unwrap().reverse();
        }
    }
}

#[test]
fn focus_copy_clips_camera_and_shake_keys_and_combines_opacity() {
    for shake in [false, true] {
        let mut v = fixture();
        v["timeline"]["medias"][0]["layerAlpha"] = json!(0.5);
        v["timeline"]["scenes"] = json!([{"sceneId":604000627,"startTime":7302,"endTime":7373}]);
        if shake {
            v["timeline"]["medias"][0]["transition"] = json!({"subCategoryIDString":603093539});
        } else {
            v["timeline"]["scenes"]
                .as_array_mut()
                .unwrap()
                .push(json!({"sceneId":604000562,"startTime":6873,"endTime":7873}));
        }
        let p = plan(&v, local_media).unwrap();
        let copy = p
            .document
            .items
            .iter()
            .find(|(_, i)| !i.masks.is_empty())
            .unwrap()
            .1;
        assert_source_window(copy, 7302, 7373);
        assert_eq!(copy.picture.opacity.keys[1].value, 0.425);
        assert_eq!(copy.picture.scale.keys.first().unwrap().at, Tick::ZERO);
        assert_eq!(
            copy.picture.scale.keys.last().unwrap().at.get(),
            ms(71).unwrap()
        );
        if shake {
            assert_eq!(copy.picture.offset_x.keys.last().unwrap().value, -0.108);
            assert_eq!(copy.picture.rotation.keys.last().unwrap().value, -8.);
        } else {
            assert!(copy.picture.scale.keys[0].value > 1.);
            assert_eq!(copy.picture.scale.keys.last().unwrap().value, 1.125);
        }
    }
}

#[test]
fn transition_resolution_uses_time_and_reports_fallback_source() {
    for (material, expected, inferred) in [
        (0, "concat.push", true),
        (603000300, "concat.hard-cut", false),
        (603093539, "concat.gaussian-blur", false),
    ] {
        let mut v = fixture();
        v["timeline"]["medias"][0]["transition"] = json!({"material":{"materialID":material},
            "subCategoryIDString":"603000001","eatDuration":100});
        v["timeline"]["medias"].as_array_mut().unwrap().reverse();
        let p = plan(&v, |_| None).unwrap();
        let r = &p.report["objects"][0];
        assert_eq!(r["transitionInferred"], inferred);
        assert_eq!(r["transitionCapability"]["known"], true);
        assert_eq!(r["transition"]["package"], expected);
        assert_eq!(p.report["objects"][1]["sourceInMs"], 7373);
        assert_eq!(
            p.document.items.iter().any(|(_, i)| i.cut_in.is_some()),
            expected == "concat.push"
        );
    }
    for (start, reason) in [(7000, "overlapping-shots"), (7500, "gap")] {
        let mut v = fixture();
        v["timeline"]["medias"][1]["startTime"] = json!(start);
        v["timeline"]["medias"][0]["transition"] =
            json!({"subCategoryIDString":603000001,"eatDuration":100});
        let p = plan(&v, |_| None).unwrap();
        assert_eq!(p.report["objects"][0]["transition"]["reason"], reason);
        assert!(p.document.items.iter().all(|(_, i)| i.cut_in.is_none()));
    }
}

#[test]
fn focus_index_preserves_first_covering_shot_and_rejects_gaps() {
    let mut v = fixture();
    v["timeline"]["medias"] = json!([
        {"startTime":0,"endTime":900,"resource":{"assetPath":"first.mp4"},"mediaClipStartTimeMs":100},
        {"startTime":100,"endTime":500,"resource":{"assetPath":"nested.mp4"}},
        {"startTime":400,"endTime":1200,"resource":{"assetPath":"long.mp4"},"mediaClipStartTimeMs":2000},
        {"startTime":2000,"endTime":2300,"resource":{"assetPath":"last.mp4"}}
    ]);
    v["timeline"]["scenes"] = json!([
        {"sceneId":604000627,"startTime":400,"endTime":500},
        {"sceneId":604000627,"startTime":800,"endTime":1200},
        {"sceneId":604000627,"startTime":1200,"endTime":1320}
    ]);
    let result = plan(&v, local_media).unwrap();
    let records = &result.report["objects"];
    assert_eq!(records[4]["sourceInMs"], 500);
    assert_eq!(records[5]["sourceInMs"], 2400);
    assert_eq!(records[6]["status"], "native-aperture");
}
