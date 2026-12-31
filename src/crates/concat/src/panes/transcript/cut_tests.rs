// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Concat contributors

//! Selection plans exercised through native edits, undo, redo and project reload.

use super::tests::word;
use super::*;

fn parallel_talk(linked: bool, rate: concat_doc::Rate) -> Document<Model> {
    use concat_doc::model::{Media, MediaKind, Size};
    let (mut doc, _) = made(&Document::new(), &Command::AddTimeline).unwrap();
    let sequence = doc_view::showing(doc.tables()).unwrap();
    let mut frame = doc.tables().sequences.get(sequence).unwrap().frame.clone();
    frame.rate = rate;
    for command in [
        Command::SetTimelineVideo { sequence, frame },
        Command::SetTimelineLinkage {
            sequence,
            on: linked,
        },
    ] {
        doc = made(&doc, &command).unwrap().0;
    }
    for name in ["talk.mp4", "other.mp4"] {
        let (next, added) = made(
            &doc,
            &Command::AddMedia {
                media: Media {
                    path: name.into(),
                    name: name.into(),
                    kind: MediaKind::Video,
                    length: concat_doc::TickLen::new(10 * concat_doc::TICKS_PER_SECOND),
                    size: Size::new(1920, 1080),
                    has_sound: true,
                    ..Default::default()
                },
            },
        )
        .unwrap();
        doc = made(
            &next,
            &Command::AddClipAtFirstFree {
                media: added.created.unwrap().typed().unwrap(),
                start: Tick::ZERO,
            },
        )
        .unwrap()
        .0;
    }
    doc
}

pub(super) fn cut_and_reopen(doc: Document<Model>, plan: Plan) -> Document<Model> {
    let command = plan.command().unwrap();
    let outcome = concat_doc::commands::run(&doc, &command, concat_doc::Origin(0)).unwrap();
    let mut history: concat_doc::History<Model, Command, ()> =
        concat_doc::History::new(doc.clone(), Default::default());
    history
        .record(
            outcome.commit.unwrap(),
            concat_doc::Entry::new(vec![command], (), ()),
        )
        .unwrap();
    let saved = concat_doc::file::write(history.current());
    let undone = history.undo().unwrap().document;
    assert!(undone.tables().items.iter().eq(doc.tables().items.iter()));
    assert_eq!(
        concat_doc::file::write(&history.redo().unwrap().document),
        saved
    );
    concat_doc::file::read(saved.as_bytes()).unwrap().document
}

#[test]
fn divided_word_cuts_only_its_clip_on_whole_frames_and_keeps_an_internal_title() {
    use concat_doc::{Rate, Snap};
    use doc_view::tick;
    for linked in [false, true] {
        for rate in [Rate::FPS_30, Rate::FPS_29_97] {
            let doc = parallel_talk(linked, rate);
            let sequence = doc_view::showing(doc.tables()).unwrap();
            let clips = transcript::clips(doc.tables(), sequence);
            let (a, b) = (clips[0].0, clips[1].0);
            let (doc, added) = made(
                &doc,
                &Command::AddTextClip {
                    start: tick(1.10),
                    len: tick(0.07).checked_since(Tick::ZERO).unwrap().to_len(),
                    lane: None,
                    above: true,
                    offset_y: None,
                    title: None,
                },
            )
            .unwrap();
            let title: ItemId = added.created.unwrap().typed().unwrap();
            let row = |from, to, text| {
                let mut w = word(0, from, text);
                w.spot.clip = a;
                w.to = tick(to);
                Row {
                    at: w.from,
                    pieces: vec![Piece::Said(w)],
                    marks: Default::default(),
                }
            };
            let mut pane = TranscriptPane {
                rows: vec![row(1.0, 1.25, "甲"), row(1.25, 1.5, "乙")],
                checked: BTreeSet::from([0]),
                ..Default::default()
            };
            let plan = pane.strike(doc.tables());
            assert_eq!(plan.clips, [a]);
            let inward = |lo, hi| {
                (
                    rate.snap(tick(lo), Snap::Ceil).unwrap(),
                    rate.snap(tick(hi), Snap::Floor).unwrap(),
                )
            };
            assert_eq!(plan.spans, [inward(1.0, 1.1), inward(1.17, 1.25)]);
            let before = doc.tables().items.get(b).unwrap().clone();
            let saved = plan.saved();
            pane.rows = vec![row(1., 1.01, "甲"), row(1.01, 1.5, "乙")];
            assert!(pane.strike(doc.tables()).command().is_none());
            let cut = cut_and_reopen(doc, plan);
            let model = cut.tables();
            let other = model.items.get(b).unwrap();
            assert_eq!(model.items.index().on_lane(other.lane).count(), 1);
            assert_eq!(other.offset, before.offset);
            assert_eq!(
                other.len.get(),
                before.len.get() - if linked { saved.get() } else { 0 }
            );
            assert!(model.items.contains(title));
            assert!(
                transcript::clips(model, sequence)
                    .iter()
                    .any(|&(id, source)| {
                        source == clips[0].1
                            && window(model.items.get(id).unwrap())
                                .is_some_and(|(start, end)| start <= 1.25 && end >= 1.5)
                    })
            );
        }
    }
}

pub(super) fn speech_facts(starts: &[f64]) -> Known {
    let words = starts
        .iter()
        .map(|&start| Word {
            start,
            end: start + 0.4,
            text: "嗯".into(),
            confidence: 1.,
            keyword: false,
        })
        .collect();
    Known {
        sound: Arc::new(Sound {
            seconds: 10.,
            levels: vec![-22; 1000],
            speech: vec![(0., 10.)],
        }),
        said: Some(Arc::new(Said {
            words,
            heard: vec![(0., 10.)],
            exact: true,
        })),
        fillers: Default::default(),
        quiet: Default::default(),
        background_gaps: Default::default(),
    }
}

#[test]
fn unchecked_pauses_survive_word_expansion_with_hints_ranges_and_distant_checks() {
    use doc_view::tick;
    let doc = parallel_talk(false, concat_doc::Rate::FPS_30);
    let model = doc.tables();
    let sequence = doc_view::showing(model).unwrap();
    let (clip, source) = transcript::clips(model, sequence)[0];
    let facts = Facts::from([(source, speech_facts(&[1., 4., 7.]))]);
    let gaps = [(0., 0.8), (1.6, 3.8), (4.6, 6.8), (7.6, 10.)].map(|(a, b)| (tick(a), tick(b)));
    for hints in [
        vec![],
        vec![sentences::Hint {
            start: tick(1.),
            end: tick(1.4),
            text: "嗯".into(),
        }],
    ] {
        let rows = sentences::lay(
            &transcript::lines(model, sequence, &facts),
            &gaps,
            &hints,
            None,
        );
        assert_eq!(rows.len(), 7);
        let mut pane = TranscriptPane {
            rows,
            hints,
            aligned: facts.clone(),
            pauses: Some(Plan {
                clips: vec![clip],
                spans: gaps[1..].to_vec(),
            }),
            review_pauses: Some(Plan {
                clips: vec![clip],
                spans: vec![gaps[0]],
            }),
            ..Default::default()
        };
        for (index, start) in [(1, 1.), (3, 4.), (5, 7.)] {
            let expected = (tick(start), tick(start + 0.4));
            pane.checked = BTreeSet::from([index]);
            assert_eq!(pane.strike(model).spans, [expected]);
            let distant = if index == 5 { 2 } else { 6 };
            pane.checked.insert(distant);
            let mut both = [expected, gaps[distant / 2]];
            both.sort();
            assert_eq!(pane.strike(model).spans, both);
            pane.checked.remove(&index);
            pane.selected = Some(((index, 0), (index, 0)));
            assert_eq!(pane.strike(model).spans, both);
            pane.selected = None;
        }
        pane.checked.clear();
        pane.selected = Some(((0, 0), (1, 0)));
        assert_eq!(pane.strike(model).spans, [(Tick::ZERO, tick(1.4))]);
    }
}

#[test]
fn parallel_words_missing_analysis_and_partial_coverage_veto_pauses_but_music_yields() {
    use concat_doc::commands::speed_from_decimal;
    let original = parallel_talk(false, concat_doc::Rate::FPS_30);
    let seq = doc_view::showing(original.tables()).unwrap();
    let clips = transcript::clips(original.tables(), seq);
    let (a, source) = clips[0];
    let (b, parallel) = clips[1];
    let (doc, _) = made(
        &original,
        &Command::SetClipSpeed {
            item: b,
            speed: speed_from_decimal(2.).unwrap(),
            ripple: false,
        },
    )
    .unwrap();
    let model = doc.tables();
    let mut speaker = speech_facts(&[1., 3.2]);
    let sound = Arc::make_mut(&mut speaker.sound);
    sound.speech = vec![(0., 2.), (3., 10.)];
    sound.levels[200..300].fill(-70);
    let mut facts = Facts::from([(source, speaker)]);
    let settings = TranscriptPane::default().settings;
    let auto = |facts: &Facts| talking_pauses(model, seq, facts, &settings, &[], false).0;
    assert!(auto(&facts).command().is_none());
    let mut other = speech_facts(&[4.4]);
    Arc::make_mut(&mut other.sound).speech.clear();
    facts.insert(parallel, other.clone());
    assert!(auto(&facts).command().is_none());
    let said = Arc::make_mut(other.said.as_mut().unwrap());
    said.words.clear();
    said.heard = vec![(0., 4.)];
    facts.insert(parallel, other.clone());
    assert!(auto(&facts).command().is_none());
    Arc::make_mut(other.said.as_mut().unwrap()).heard = vec![(0., 10.)];
    facts.insert(parallel, other);
    let approved = auto(&facts);
    assert_eq!(approved.clips, [a]);
    assert_eq!(approved.spans.len(), 1);
    let mut pane = TranscriptPane {
        rows: sentences::lay(&[], &approved.spans, &[], None),
        checked: BTreeSet::from([0]),
        pauses: Some(approved.clone()),
        aligned: facts,
        ..Default::default()
    };
    assert_eq!(pane.strike(model), approved);
    // A verified review gap must use the same veto and target rules.
    let speaker = pane.aligned.get_mut(&source).unwrap();
    Arc::make_mut(&mut speaker.sound).levels[200..300].fill(-22);
    speaker.background_gaps = vec![transcript::BackgroundGap {
        start: 2.,
        end: 3.,
        review: true,
    }]
    .into();
    let review = |facts: &Facts| talking_pauses(model, seq, facts, &settings, &[], true).1;
    assert_eq!(review(&pane.aligned).clips, [a]);
    pane.aligned.remove(&parallel);
    assert!(review(&pane.aligned).command().is_none());
    let before = model.items.get(b).unwrap().clone();
    let cut = cut_and_reopen(doc, approved);
    assert_eq!(cut.tables().items.get(b).unwrap(), &before);
}

#[test]
fn coincident_captions_do_not_prove_translation_or_source_identity() {
    use concat_doc::commands::LaneFlag;
    use doc_view::tick;
    for linked in [true, false] {
        let mut doc = parallel_talk(linked, concat_doc::Rate::FPS_30);
        let seq = doc_view::showing(doc.tables()).unwrap();
        let clips = transcript::clips(doc.tables(), seq);
        let (clip, source) = clips[0];
        let mut independent = Vec::new();
        for (text, heard, hide, shift) in [
            ("嗯", Some(clip), false, 0.),
            ("um", Some(clip), false, 0.),
            ("解说", None, false, 0.),
            ("嗯", None, true, 0.),
            ("other", Some(clips[1].0), false, 1. / 30.),
        ] {
            let (next, added) = made(
                &doc,
                &Command::PlaceCaptions {
                    cues: vec![Cue {
                        start: tick(2. + shift),
                        len: tick(0.4)
                            .checked_since(Tick::ZERO)
                            .unwrap()
                            .to_len()
                            .unwrap(),
                        words: text.into(),
                        times: vec![],
                        heard,
                    }],
                    look: CaptionLook::default(),
                    lane: None,
                },
            )
            .unwrap();
            doc = next;
            let lane = added.created.unwrap().typed().unwrap();
            let id = doc.tables().items.index().on_lane(lane).next().unwrap().0;
            if heard != Some(clip) {
                independent.push((id, text));
            }
            if hide {
                doc = made(
                    &doc,
                    &Command::SetTrackFlag {
                        lane,
                        flag: LaneFlag::Visible,
                        value: false,
                    },
                )
                .unwrap()
                .0;
            }
        }
        let mut w = word(1, 2., "嗯");
        w.spot.clip = clip;
        w.filler = Some(Kind::Hesitation);
        let pane = TranscriptPane {
            aligned: Facts::from([(source, speech_facts(&[0.5, 2., 4.]))]),
            checked: BTreeSet::from([0]),
            rows: vec![Row {
                at: w.from,
                pieces: vec![Piece::Said(w)],
                marks: Default::default(),
            }],
            ..Default::default()
        };
        let plan = pane.strike(doc.tables());
        assert_eq!(plan.clips, [clip]);
        assert!(
            plan.spans
                .iter()
                .all(|&(a, b)| b <= tick(2.) || a >= tick(2.4 + 1. / 30.))
        );
        let cut = cut_and_reopen(doc, plan);
        for (id, text) in independent {
            let item = cut.tables().items.get(id).unwrap();
            assert_eq!(doc_view::title(item).unwrap().content, text);
        }
    }
}

#[test]
fn ambiguous_repeats_require_a_manual_choice_in_both_views() {
    let doc = parallel_talk(false, concat_doc::Rate::FPS_30);
    let model = doc.tables();
    let sequence = doc_view::showing(model).unwrap();
    let (_, source) = transcript::clips(model, sequence)[0];
    for (tokens, confidence, review) in [
        (vec!["注意安全", "注意安全"], 1., true),
        (vec!["今天", "嗯", "今天", "出发"], 0.4, true),
        (vec!["今天", "嗯", "今天", "出发"], 1., false),
    ] {
        let mut known = speech_facts(&[1., 1.5, 2., 2.5][..tokens.len()]);
        let said = Arc::make_mut(known.said.as_mut().unwrap());
        said.exact = false;
        for (word, text) in said.words.iter_mut().zip(tokens) {
            word.text = text.into();
        }
        let second = said.words.len().saturating_sub(2).max(1);
        said.words[second].confidence = confidence;
        known.fillers = fillers::find(said, &known.sound, Some("zh")).into();
        let facts = Facts::from([(source, known)]);
        let mut lines = transcript::lines(model, sequence, &facts);
        invalid::visible_repeats(&mut lines);
        let mut rows = sentences::lay(&lines, &[], &[], None);
        invalid::isolate(&mut rows);
        invalid::keep_last_attempt(&mut rows);
        let mut pane = TranscriptPane {
            review_repeats: invalid::review_repeats(model, &facts, &lines),
            rows,
            aligned: facts,
            lines,
            ..Default::default()
        };
        assert_eq!(pane.rows[0].suggestion(), Some(Kind::Repeat));
        assert_eq!(pane.needs_listening(&pane.rows[0]), review);
        pane.checked = pane.invalid_indices();
        pane.refresh_fillers(model);
        assert_eq!(pane.suggestions_by_kind()[1], i32::from(!review));
        assert_eq!(pane.strike(model).command().is_none(), review);
        assert_eq!(pane.fillers.take().unwrap().command().is_none(), review);
        if review {
            pane.toggle_row(0);
            assert!(pane.strike(model).command().is_some());
        }
    }
}
