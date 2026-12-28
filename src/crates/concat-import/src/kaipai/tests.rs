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
fn native_transition_needs_a_positive_duration_and_an_adjacent_cut() {
    let mut v = fixture();
    v["timeline"]["medias"][0]["transition"] =
        json!({"subCategoryIDString":"603000300","eatDuration":1000});
    let result = plan(&v, |_| None).unwrap();
    let incoming = result
        .document
        .items
        .iter()
        .find(|(_, i)| i.cut_in.is_some())
        .unwrap()
        .1;
    assert_eq!(incoming.start.get(), ms(7373).unwrap());
    assert_eq!(
        incoming.cut_in.as_ref().unwrap().len.get(),
        ms(1000).unwrap()
    );
    for (end, duration) in [(7373, 0), (7370, 1000)] {
        v["timeline"]["medias"][0]["endTime"] = json!(end);
        v["timeline"]["medias"][0]["transition"]["eatDuration"] = json!(duration);
        let result = plan(&v, |_| None).unwrap();
        assert!(
            result
                .document
                .items
                .iter()
                .all(|(_, i)| i.cut_in.is_none())
        );
    }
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
    let result = plan(&v, |_| None).unwrap();
    let cut = &result.report["objects"][0]["transition"];
    assert_eq!(
        (cut["outMs"].as_i64(), cut["inMs"].as_i64()),
        (Some(125), Some(167))
    );
    for (_, i) in result.document.items.iter() {
        let keys = &i.picture.scale.keys;
        assert!(i.cut_in.is_none());
        assert_eq!(i.effects.len(), 1);
        let at_cut = if i.start == Tick::ZERO {
            keys.last()
        } else {
            keys.first()
        };
        assert_eq!(at_cut.unwrap().value, 1.125);
    }
}
