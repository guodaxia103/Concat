// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Concat contributors

//! Local media only. Rebuild missing facts explicitly, then verify disk readback.

use super::*;
use concat_speech::transcribe::Transcriber;

pub(super) fn populate() -> Option<Transcriber> {
    (std::env::var("CONCAT_TEST_POPULATE").as_deref() == Ok("1")).then(Transcriber::new)
}

pub(super) fn cached_facts(
    doc: &Model,
    model: &str,
    language: Option<&str>,
    transcriber: Option<&Transcriber>,
) -> Facts {
    let data = std::env::var_os("CONCAT_TEST_CACHE").unwrap();
    let dirs = concat_host::dirs::AppDirs::under(Path::new(&data));
    let (heard_by, exact) = hearing(&dirs, model, language);
    assert_eq!(heard_by, model, "unexpected recognizer fallback");
    let cancel = AtomicBool::new(false);
    let mut facts = Facts::new();
    for (source, windows) in files(doc) {
        let path = &doc.media.get(source.0).unwrap().path;
        let file = Path::new(path);
        let stream = source.1;
        if transcriber.is_some() {
            Sound::of(&dirs, file, stream, &cancel, &mut |_| {}).unwrap();
        }
        let mut sound = Sound::known(&dirs, file, stream).expect("missing sound cache");
        if model == concat_speech::sensevoice::ID {
            background::retry_empty(&dirs, file, stream, &mut sound, &cancel);
        }
        if let Some(engine) = transcriber {
            let mut listen = |from: f64, long: f64| {
                let request = TranscribeRequest {
                    path: path.clone(),
                    audio_stream: stream,
                    source_start: from,
                    window: long,
                    model_id: model.to_owned(),
                    language: language.map(str::to_owned),
                    speech: Some(
                        sound
                            .speech
                            .iter()
                            .map(|&(a, b)| (a.max(from) - from, b.min(from + long) - from))
                            .filter(|(a, b)| a < b)
                            .collect(),
                    ),
                };
                engine.transcribe(&dirs, &request, |_| {})
            };
            let mut listener = Listener {
                model,
                language,
                exact,
                listen: &mut listen,
            };
            Said::of(
                &dirs,
                file,
                stream,
                &sound,
                &windows,
                &mut listener,
                &cancel,
            )
            .unwrap();
        }
        let said = Said::known(&dirs, file, stream, model, language);
        let fact = known(sound, said, language, &dirs, (file, stream), model, &cancel);
        assert!(left(&fact, &windows, model) <= 0.0, "incomplete cache");
        facts.insert(source, fact);
    }
    assert!(!facts.is_empty(), "no audible media");
    facts
}

// Follow make() through its optional caption edit and the actual native commit.
// Each entry point starts from the original project, never a previous edit.
pub(super) fn verify_batches(
    pane: &mut TranscriptPane,
    document: &Document<Model>,
    main: &Plan,
    check: impl Fn(&Plan),
) {
    let doc = document.tables();
    let verify = |pane: &TranscriptPane, plan: &Plan| {
        check(plan);
        if let Some(command) = plan.clone().command() {
            let command = if pane.capture_cut(&plan.spans).is_some() {
                pane.cut_command(doc, command)
            } else {
                command
            };
            let (edited, _) = made(document, &command).expect("valid batch edit");
            assert!(!Document::ptr_eq(document, &edited));
        }
    };
    verify(pane, main);
    verify(pane, pane.pauses.as_ref().unwrap());
    verify(pane, pane.fillers.as_ref().unwrap());
    for mask in 1..=7 {
        pane.select_suggestions(mask);
        assert!(
            pane.checked
                .iter()
                .all(|&i| !pane.needs_listening(&pane.rows[i]))
        );
        let plan = pane.strike(doc);
        if mask == 7 {
            assert_eq!(&plan, main);
        }
        verify(pane, &plan);
    }
}

#[test]
fn empty_caption_lane_accepts_edits_but_two_occupied_lanes_refuse_them() {
    let doc = manuscript::tests::source_project().document;
    let seq = doc_view::showing(&doc).unwrap();
    let row = manuscript::tests::source_row(&doc, seq);
    let edited = [row.corrected("Proofread").unwrap()];
    let original = [row];
    let ends = BTreeMap::new();
    let empty = Command::PlaceCaptions {
        cues: vec![],
        look: CaptionLook::default(),
        lane: None,
    };
    let (vacant, _) = made(&doc, &empty).unwrap();
    assert!(vacant.lanes.iter().any(|(_, lane)| lane.captions.is_some()));
    let publish = manuscript::publish(&vacant, seq, &original, &ends).unwrap();
    let (single, _) = made(&vacant, &publish).unwrap();
    let edit = manuscript::sync(&single, seq, &original, &edited, &ends).unwrap();
    let (updated, _) = made(&single, &edit).unwrap();
    let mut restored = original.to_vec();
    manuscript::restore(&manuscript::tests::reopen(&updated), seq, &mut restored);
    assert_eq!(restored, edited);
    let (dual, _) = made(&single, &publish).unwrap();
    assert!(manuscript::publish(&dual, seq, &original, &ends).is_none());
    assert!(manuscript::sync(&dual, seq, &original, &edited, &ends).is_none());
}
