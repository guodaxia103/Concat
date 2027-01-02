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
fn shared_word_timing_requires_the_whole_piece_including_whitespace() {
    let sentence = json!({"showWordList":[
        {"word":"山","showStartTime":100,"showEndTime":200},
        {"word":" "},
        {"word":"🌊","showStartTime":200,"showEndTime":300}
    ]});
    let timed = words(&sentence, "山 🌊", 100, 300).unwrap();
    assert_eq!((timed[1].from, timed[1].to), (2, 3));
    for mismatch in ["山", "山🌊", "山 🌊。", "海 🌊"] {
        assert!(words(&sentence, mismatch, 100, 300).is_none());
    }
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

#[test]
fn vertical_ranges_keep_repeated_words_and_non_bmp_glyphs() {
    let mut v = sample();
    let b = &mut v["timeline"]["bubbles"][0];
    b["bubbleFormula"]["textPieceFormulas"] = json!([{"text":"甲乙 甲乙𠮷","isVertical":true,
        "highlightTexts":[{"start":1,"length":1},{"start":3,"length":3}]}]);
    b["subtitleFormula"]["splitSentence"]["showWordList"] = json!([
        {"word":"甲乙","showStartTime":2000,"showEndTime":2400},
        {"word":" "},{"word":"甲乙𠮷","showStartTime":2400,"showEndTime":2900}
    ]);
    for id in [610000022, 610000010] {
        v["timeline"]["bubbles"][0]["animation"]["openingAnimation"]["materialId"] = json!(id);
        let result = plan(&v, |_| None).unwrap();
        let Content::Title(t) = &result.document.items.iter().next().unwrap().1.content else {
            panic!()
        };
        assert_eq!(t.content, "甲\n乙\n甲\n乙\n𠮷");
        assert_eq!((t.runs[0].start, t.runs[0].end), (2, 3));
        assert_eq!((t.runs[1].start, t.runs[1].end), (4, 9));
        if id == 610000022 {
            assert_eq!(t.words.len(), 2);
            assert_eq!(
                (t.words[1].from, t.words[1].to, t.words[1].start),
                (4, 9, 0.4)
            );
        } else {
            assert_eq!(t.words.len(), 5);
            assert!(
                t.words
                    .iter()
                    .all(|w| w.from % 2 == 0 && w.to == w.from + 1)
            );
        }
    }
}

#[test]
fn edited_label_respects_colour_and_fixed_edge_after_package_zoom() {
    for (width, height) in [(1920, 1080), (1080, 1920)] {
        let mut v = sample();
        v["timeline"]["size"] = json!({"width":width,"height":height});
        v["timeline"]["bubbles"][0] = json!({"type":5,"materialID":605126314,"startTime":0,"endTime":1000,
            "fixedPositionType":1,"fixedPosition":0.11,
            "bubbleFormula":{"relativeCenterX":0.2,"zoomScale":2,
            "textPieceFormulas":[{"text":"长标题依旧可以自己改色","isTextColorChangedByUser":true,
            "textColor":"#0000ff","showShadow":true,"showStroke":false}]}});
        let result = plan(&v, |_| None).unwrap();
        let item = result.document.items.iter().next().unwrap().1;
        let Content::Title(t) = &item.content else {
            panic!()
        };
        assert_eq!(
            (t.color.r, t.color.b, t.stroke_width, t.shadow),
            (0, 255, 0., true)
        );
        let half =
            t.font_size * t.content.chars().count() as f64 * height as f64 / (2. * width as f64);
        assert!(item.picture.offset_x.value + 0.5 - half >= 0.11 - 1e-8);
    }
}

#[test]
fn parent_coverage_is_reported_without_duplicating_text() {
    for (a, b, expected) in [
        (0, 400, "partial"),
        (1000, 1400, "disjoint"),
        (0, 1000, "full"),
    ] {
        let mut v = sample();
        v["timeline"]["bubbles"] = json!([
            {"itemId":"p","type":4,"startTime":0,"endTime":1000,"bubbleMapIDs":["c"],
            "bubbleFormula":{"textPieceFormulas":[{"text":"父句"}]}},
            {"itemId":"c","type":9,"startTime":a,"endTime":b,"bubbleFormula":{"textPieceFormulas":[{"text":"子句"}]}},
            {"itemId":"h","type":9,"bubbleMapIDs":["p"],"startTime":0,"endTime":1000,"isBubbleShow":false}
        ]);
        let result = plan(&v, |_| None).unwrap();
        assert_eq!(result.report["objects"][0]["childCoverage"], expected);
        let row = &result.report["objects"][0];
        assert_eq!(row["status"], "parent-only");
        assert_eq!(row["uncoveredMs"], 1000 - (b.min(1000) - a));
        if expected == "full" {
            assert!(row.get("firstGapMs").is_none());
        } else {
            assert_eq!(row["firstGapMs"], json!([if a > 0 { 0 } else { b }, 1000]));
        }
        assert_eq!(result.document.items.len(), 1);
    }
}

#[test]
fn reciprocal_children_preserve_a_one_millisecond_gap_without_inserting_a_title() {
    let mut v = sample();
    v["timeline"]["bubbles"] = json!([
        {"itemId":"p","type":4,"startTime":100,"endTime":1099,"bubbleMapIDs":["a","b"],
         "bubbleFormula":{"textPieceFormulas":[{"text":"跨过河流回家"}]}},
        {"itemId":"b","type":9,"startTime":739,"endTime":1099,"bubbleMapIDs":["p"],
         "bubbleFormula":{"textPieceFormulas":[{"text":"回家"}]}},
        {"itemId":"a","type":9,"startTime":100,"endTime":738,"bubbleMapIDs":["p"],
         "bubbleFormula":{"textPieceFormulas":[{"text":"跨过河流"}]}}
    ]);
    let result = plan(&v, |_| None).unwrap();
    let row = &result.report["objects"][0];
    assert_eq!(row["childCoverage"], "partial");
    assert_eq!(row["uncoveredMs"], 1);
    assert_eq!(row["firstGapMs"], json!([738, 739]));
    assert_eq!(result.document.items.len(), 2);
    assert_eq!(result.report["objects"][1]["startMs"], 739);
    assert_eq!(result.report["objects"][2]["endMs"], 738);
}

#[test]
fn parent_gap_totals_clip_overlap_and_include_all_matching_children() {
    let mut v = sample();
    v["timeline"]["bubbles"] = json!([
        {"itemId":"p","type":4,"startTime":100,"endTime":1100,"bubbleMapIDs":["c"]},
        {"itemId":"c","type":9,"startTime":0,"endTime":300,
         "bubbleFormula":{"textPieceFormulas":[{"text":"甲"}]}},
        {"itemId":"c","type":9,"startTime":200,"endTime":400,
         "bubbleFormula":{"textPieceFormulas":[{"text":"乙"}]}},
        {"type":9,"startTime":500,"endTime":800,"bubbleMapIDs":["p"],
         "bubbleFormula":{"textPieceFormulas":[{"text":"丙"}]}}
    ]);
    let result = plan(&v, |_| None).unwrap();
    let row = &result.report["objects"][0];
    assert_eq!(row["childCoverage"], "partial");
    assert_eq!(row["firstGapMs"], json!([400, 500]));
    assert_eq!(row["uncoveredMs"], 400);
    v["timeline"]["bubbles"][0]["endTime"] = Value::Null;
    let result = plan(&v, |_| None).unwrap();
    let row = &result.report["objects"][0];
    assert_eq!(row["childCoverage"], "unknown");
    assert!(row.get("uncoveredMs").is_none() && row.get("firstGapMs").is_none());
}

#[test]
fn motion_reports_known_fade_unknown_and_disabled_stages() {
    let mut v = sample();
    let b = &mut v["timeline"]["bubbles"][0];
    b["subtitleFormula"] = Value::Null;
    b["animation"] = json!({
        "openingAnimation":{"materialId":610059016,"duration":200},
        "endingAnimation":{"materialId":610999999,"duration":100},
        "loopingAnimation":{"materialId":610000003,"clipEnabled":false}
    });
    let result = plan_with_resources(&v, |_| None, |_| None, |_, _| None, &mut ()).unwrap();
    let motion = &result.report["objects"][0]["pieces"][0]["motion"];
    assert_eq!(motion[0]["capability"]["known"], true);
    assert_eq!(motion[0]["effect"], "fade");
    assert_eq!(motion[0]["reason"], "missing-word-timing");
    assert_eq!(motion[1]["capability"]["known"], false);
    assert_eq!(motion[1]["status"], "skipped");
    assert_eq!(motion[2]["status"], "disabled");
    assert_eq!(
        result
            .document
            .items
            .iter()
            .next()
            .unwrap()
            .1
            .picture
            .opacity
            .keys
            .len(),
        2
    );
}

#[test]
fn source_layers_remain_distinct_from_overlap_lanes() {
    let mut v = sample();
    let mut b = v["timeline"]["bubbles"][0].clone();
    b["layerIndex"] = json!(14);
    let mut other = b.clone();
    other["layerIndex"] = json!(27);
    v["timeline"]["bubbles"] = json!([b, b, other]);
    let result = plan(&v, |_| None).unwrap();
    let records = &result.report["objects"];
    for (i, layer) in [14, 14, 27].iter().enumerate() {
        assert_eq!(records[i]["sourceLayerIndex"], *layer);
        assert_eq!(records[i]["items"][0]["lane"], i);
    }
}

#[test]
fn glyph_limit_keeps_over_budget_words_without_splitting() {
    let mut v = sample();
    let b = &mut v["timeline"]["bubbles"][0];
    b["animation"]["openingAnimation"]["materialId"] = json!(610000010);
    b["subtitleFormula"]["splitSentence"]["showWordList"] = json!([
        {"word":"山海","showStartTime":2000,"showEndTime":2900}
    ]);
    for (limit, expected) in [(2, 2), (1, 1)] {
        let result = plan_with_budget(
            &v,
            |_| Ok(None),
            |_| None,
            |_, _| None,
            &mut (),
            Budget {
                typewriter_glyphs: limit,
                ..Default::default()
            },
        )
        .unwrap();
        let piece = &result.report["objects"][0]["pieces"][0];
        assert_eq!(piece["words"], expected);
        let Content::Title(title) = &result.document.items.iter().next().unwrap().1.content else {
            panic!()
        };
        assert_eq!(title.words.len(), expected);
        if expected == 1 {
            assert_eq!(piece["motion"][0]["reason"], "glyph-budget");
            assert_eq!(
                (title.words[0].from, title.words[0].to, title.words[0].end),
                (0, 2, 0.9)
            );
        }
    }
}

#[test]
fn out_of_order_highlights_keep_first_match_and_indexed_marks_after_search_limit() {
    let mut v = sample();
    let p = &mut v["timeline"]["bubbles"][0]["bubbleFormula"]["textPieceFormulas"][0];
    p["highlightTexts"] = json!([
        {"start":1,"length":1,"color":"#0000ff"},
        {"start":0,"length":2},"山",{"start":0,"length":1,"color":"#ff0000"}
    ]);
    let result = plan_with_budget(
        &v,
        |_| Ok(None),
        |_| None,
        |_, _| None,
        &mut (),
        Budget {
            text_search_bytes: 0,
            ..Default::default()
        },
    )
    .unwrap();
    let Content::Title(title) = &result.document.items.iter().next().unwrap().1.content else {
        panic!()
    };
    assert!(title.words.iter().all(|w| w.keyword));
    assert_eq!(title.runs.len(), 2);
    assert_eq!(title.runs[0].color.unwrap().r, 255);
    assert_eq!(title.runs[1].color.unwrap().b, 255);
    assert_eq!(
        result.report["objects"][0]["pieces"][0]["skippedHighlights"],
        2
    );
}
