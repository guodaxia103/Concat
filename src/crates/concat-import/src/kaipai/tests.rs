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
