// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;
use concat_doc::model::WordMotionKind;

fn sample() -> Value {
    json!({"format":"actionstudio.kpfTimeline","type":"kpfTimelineDraft","schemaVersion":2,
    "timeline":{"timelineVersion":3,"size":{"width":1920,"height":1080},
    "bubbles":[{"type":9,"startTime":2000,"endTime":2900,"fixedPositionType":1,"fixedPosition":0.1,
     "animation":{"openingAnimation":{"materialId":610000022,"duration":417}},
     "bubbleFormula":{"relativeCenterX":0.21,"relativeCenterY":0.674,"textPieceFormulas":[
         {"fontID":"101","text":"山海","textColor":"#ff92b0ff","highlightTexts":[{"start":1,"length":1,"textColor":"#f5f390"}]}]},
     "subtitleFormula":{"splitSentence":{"showWordList":[
         {"word":"山","showStartTime":2000,"showEndTime":2400},
         {"word":"海","showStartTime":2400,"showEndTime":2900}]}}
    }]}})
}

#[test]
fn spoken_highlights_keep_unicode_ranges_and_relative_times() {
    let result = plan_with_fonts(
        &sample(),
        |_| None,
        |_| Some(("TestFont".into(), "test.ttf".into())),
    )
    .unwrap();
    let doc = result.document;
    let item = doc.items.iter().next().unwrap().1;
    let Content::Title(t) = &item.content else {
        panic!()
    };
    assert_eq!(t.font_family, "TestFont");
    assert_eq!(t.color.r, 255);
    assert_eq!(t.runs[0].start, 1);
    assert_eq!(t.runs[0].end, 2);
    assert_eq!(t.runs[0].color.unwrap().g, 243);
    assert_eq!(t.words[1].start, 0.4);
    assert!(t.words[1].keyword && !t.words[0].keyword);
    let looks = t.word_looks.as_ref().unwrap();
    assert_eq!(looks.upcoming.opacity, Some(0.));
    assert_eq!(looks.motion.as_ref().unwrap().kind, WordMotionKind::Rise);
    assert!((item.picture.offset_x.value + 0.29).abs() < 1e-6);
    assert!((item.picture.offset_y.value - 0.174).abs() < 1e-6);
}

#[test]
fn template_title_uses_two_distinct_boxes() {
    let mut v = sample();
    v["timeline"]["bubbles"][0] = json!({"type":6,"startTime":0,"endTime":3000,"materialID":605176156,
        "bubbleFormula":{"relativeCenterX":0.5,"relativeCenterY":0.196,
        "textPieceFormulas":[{"text":"第一行"},{"text":"第二行"}]}});
    let result = plan(&v, |_| None).unwrap();
    let pieces = &result.report["objects"][0]["pieces"];
    let y = |i: usize| pieces[i]["center"][1].as_f64().unwrap();
    assert!((y(0) - 0.079).abs() < 1e-6);
    assert!((y(1) - 0.195).abs() < 1e-6);
    assert!(pieces[0]["size"].as_f64().unwrap() > pieces[1]["size"].as_f64().unwrap());
}

#[test]
fn bounded_motion_settles_at_original_anchor() {
    for id in [
        610076118, 610000001, 610000003, 610000004, 610056465, 610064519, 610053550,
    ] {
        let mut v = sample();
        v["timeline"]["bubbles"][0]["animation"]["openingAnimation"] =
            json!({"materialId":id,"duration":1200});
        let result = plan(&v, |_| None).unwrap();
        let item = result.document.items.iter().next().unwrap().1;
        let pic = &item.picture;
        let mut keyed = false;
        for channel in [&pic.offset_x, &pic.offset_y, &pic.scale, &pic.opacity] {
            if let Some(last) = channel.keys.last() {
                keyed = true;
                assert!(last.at.get() <= ms(900).unwrap());
                assert_eq!(last.value, channel.value);
                assert!(channel.keys.windows(2).all(|k| k[0].at < k[1].at));
            }
        }
        assert!(keyed);
    }
}

#[test]
fn absent_alignment_falls_back_to_fade_and_no_fabricated_keywords() {
    let mut v = sample();
    let b = &mut v["timeline"]["bubbles"][0];
    b["subtitleFormula"] = Value::Null;
    b["bubbleFormula"]["textPieceFormulas"][0]["highlightTexts"] = json!([]);
    let result = plan(&v, |_| None).unwrap();
    let item = result.document.items.iter().next().unwrap().1;
    let Content::Title(title) = &item.content else {
        panic!()
    };
    assert!(title.runs.is_empty() && title.words.is_empty() && title.word_looks.is_none());
    assert_eq!(item.picture.opacity.keys.len(), 2);
}

#[test]
fn mismatched_show_word_list_falls_back_to_static_caption() {
    let mut v = sample();
    // The saved word units do not concatenate to the displayed text.  Import
    // must keep the caption editable while avoiding incorrect per-word timing.
    v["timeline"]["bubbles"][0]["subtitleFormula"]["splitSentence"]["showWordList"] = json!([
        {"word":"山","showStartTime":2000,"showEndTime":2400},
        {"word":"山","showStartTime":2400,"showEndTime":2900}
    ]);
    let result = plan(&v, |_| None).unwrap();
    let item = result.document.items.iter().next().unwrap().1;
    let Content::Title(title) = &item.content else {
        panic!("expected caption title")
    };
    assert!(title.words.is_empty());
    assert!(
        result.report["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| warning == "Some words lack matching timing. Kept static text.")
    );
}

#[test]
fn relative_center_is_converted_from_top_left_normalized_coordinates_on_three_aspects() {
    for (width, height) in [(1920, 1080), (1080, 1920), (1080, 1080)] {
        let mut v = sample();
        v["timeline"]["size"] = json!({"width":width,"height":height});
        let result = plan(&v, |_| None).unwrap();
        let item = result.document.items.iter().next().unwrap().1;
        // KaiPai stores the center from the top-left in [0,1]. Concat's
        // Picture offset is center-origin, hence x/y minus one half.
        assert!((item.picture.offset_x.value - (0.21 - 0.5)).abs() < 1e-6);
        assert!((item.picture.offset_y.value - (0.674 - 0.5)).abs() < 1e-6);
    }
}

#[test]
fn visible_type_nine_child_suppresses_covered_type_four_parent() {
    let mut v = sample();
    v["timeline"]["bubbles"] = json!([
        {"itemId":"parent","type":4,"startTime":0,"endTime":900,
         "bubbleFormula":{"textPieceFormulas":[{"text":"父句"}]}},
        {"itemId":"child","type":9,"bubbleMapIDs":["parent"],"startTime":0,"endTime":900,
         "bubbleFormula":{"textPieceFormulas":[{"text":"子句"}]}}
    ]);
    let result = plan(&v, |_| None).unwrap();
    let titles = result
        .document
        .items
        .iter()
        .filter(|(_, item)| matches!(item.content, Content::Title(_)))
        .count();
    assert_eq!(titles, 1);
    let statuses: Vec<_> = result.report["objects"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|object| object["status"].as_str())
        .collect();
    assert!(statuses.contains(&"parent-only"));
    assert!(statuses.contains(&"editable-static"));
}

#[test]
fn stm0213_corrects_only_the_first_bilingual_row_baseline() {
    let mut v = sample();
    v["timeline"]["bubbles"][0]["materialID"] = json!(605149480);
    v["timeline"]["bubbles"][0]["bubbleFormula"]["relativeCenterY"] = json!(0.7583333);
    v["timeline"]["bubbles"][0]["bubbleFormula"]["textPieceFormulas"] = json!([
        {"text":"大家好"},
        {"text":"Hello everyone"}
    ]);
    v["timeline"]["bubbles"][0]["subtitleFormula"] = Value::Null;
    let result = plan(&v, |_| None).unwrap();
    let mut items: Vec<_> = result
        .document
        .items
        .iter()
        .filter_map(|(_, item)| matches!(item.content, Content::Title(_)).then_some(item))
        .collect();
    items.sort_by_key(|item| match &item.content {
        Content::Title(title) if title.content == "大家好" => 0,
        _ => 1,
    });
    assert_eq!(items.len(), 2);
    let row_gap = 0.075 * 1.35;
    assert!(
        (items[0].picture.offset_y.value - (0.7583333 - 0.5 - row_gap / 2. + 0.018)).abs() < 1e-6
    );
    assert!((items[1].picture.offset_y.value - (0.7583333 - 0.5 + row_gap / 2.)).abs() < 1e-6);
}

#[test]
fn typewriter_motion_splits_timed_words_into_glyphs() {
    let mut v = sample();
    v["timeline"]["bubbles"][0]["animation"]["openingAnimation"] =
        json!({"materialId":610000010,"duration":200});
    v["timeline"]["bubbles"][0]["bubbleFormula"]["textPieceFormulas"][0]["text"] = json!("hello");
    v["timeline"]["bubbles"][0]["subtitleFormula"]["splitSentence"]["showWordList"] =
        json!([{"word":"hello","showStartTime":2000,"showEndTime":2900}]);
    let result = plan(&v, |_| None).unwrap();
    let item = result.document.items.iter().next().unwrap().1;
    let Content::Title(title) = &item.content else {
        panic!("expected title")
    };
    assert_eq!(title.words.len(), 5);
    assert_eq!(title.words[0].from, 0);
    assert_eq!(title.words[4].to, 5);
    assert!(
        title
            .words
            .windows(2)
            .all(|pair| pair[0].end <= pair[1].start)
    );
}

#[test]
fn text_quick_cut_label_keeps_red_package_style() {
    let mut v = sample();
    v["timeline"]["bubbles"][0] = json!({
        "type": 5,
        "startTime": 0,
        "endTime": 1200,
        "materialID": 605126314,
        "bubbleFormula": {
            "relativeCenterX": 0.2,
            "relativeCenterY": 0.45,
            "textPieceFormulas": [{"fontID":"100100086","text":"文字快剪"}]
        }
    });
    let result = plan_with_fonts(
        &v,
        |_| None,
        |_| Some(("HYRuiYiSongW".into(), "test.ttf".into())),
    )
    .unwrap();
    let item = result.document.items.iter().next().unwrap().1;
    let Content::Title(title) = &item.content else {
        panic!("expected label title")
    };
    assert_eq!(
        title.color,
        concat_doc::model::Color {
            r: 151,
            g: 48,
            b: 35,
            a: 255
        }
    );
    assert_eq!(title.stroke_color, concat_doc::model::Color::WHITE);
    assert!(title.font_size > 0.1);
    assert!((item.picture.offset_x.value + 0.3).abs() < 1e-6);
}
