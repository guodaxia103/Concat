// SPDX-License-Identifier: AGPL-3.0-or-later

//! Start quick cut on the first talking video, never on opening an existing edit.

use super::*;
use concat_doc::model::{MediaId, MediaKind};

pub(super) struct Placement {
    sequence: SequenceId,
    clips: Vec<(ItemId, Source)>,
    state: PlacementState,
    script: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PlacementState {
    Recognizing,
    Stopped,
    Queued,
    Published,
}

fn protected(doc: &Model, seq: SequenceId) -> bool {
    doc.lanes.index().of(seq).any(|(id, _)| {
        doc.lanes
            .get(id)
            .is_some_and(|lane| lane.captions.is_some())
    })
}

impl Placement {
    fn current(&self, doc: &Model) -> bool {
        doc_view::showing(doc) == Some(self.sequence)
            && !protected(doc, self.sequence)
            && self.clips == transcript::clips(doc, self.sequence)
    }
}

impl TranscriptPane {
    pub(crate) fn starts_placement(&self, doc: &Model, command: &Command) -> bool {
        let video = |id: &MediaId| {
            doc.media
                .get(*id)
                .is_some_and(|m| m.kind == MediaKind::Video && m.has_sound && !m.placeholder)
        };
        let eligible = match command {
            Command::AddClip { media, .. } | Command::AddClipAtFirstFree { media, .. } => {
                video(media)
            }
            Command::AddClipsInSequence { media, .. } => media.iter().any(video),
            _ => false,
        };
        eligible
            && doc_view::showing(doc)
                .is_some_and(|seq| !protected(doc, seq) && transcript::clips(doc, seq).is_empty())
    }

    pub(crate) fn start_placement(&mut self, studio: &Studio) {
        let doc = studio.committed();
        let Some(sequence) = doc_view::showing(doc) else {
            return;
        };
        let clips = transcript::clips(doc, sequence);
        if clips.is_empty() {
            return;
        }
        self.automatic = Some(Placement {
            sequence,
            clips,
            state: PlacementState::Recognizing,
            script: None,
        });
        // Never start a model download on a drop.
        self.then_listen = model(studio).is_some() || studio.settings.checking_speech;
        if !self.then_listen || fetched(studio).is_some() {
            self.open_review();
        }
    }

    pub(super) fn open_review(&mut self) {
        self.open_request = self.open_request.wrapping_add(1);
    }

    // Skip the modal for cache hits, model downloads and manual jobs.
    pub(crate) fn recognizing_drop(&self) -> bool {
        self.active_drop() && matches!(self.work, Work::Looking | Work::Listening)
    }

    pub(super) fn active_drop(&self) -> bool {
        self.automatic
            .as_ref()
            .is_some_and(|p| p.state == PlacementState::Recognizing)
    }

    // Keep the target for an explicit retry, without letting a late worker
    // completion publish anything after cancellation.
    pub(super) fn stop_drop(&mut self) {
        if let Some(p) = &mut self.automatic {
            p.state = PlacementState::Stopped;
        }
    }

    pub(crate) fn stopped_drop(&self) -> bool {
        self.automatic
            .as_ref()
            .is_some_and(|p| p.state == PlacementState::Stopped)
    }

    pub(super) fn retry_drop(&mut self, script: Option<String>) {
        self.failed.clear();
        self.message.clear();
        if let Some(p) = &mut self.automatic
            && p.state == PlacementState::Stopped
        {
            p.script = script;
            p.state = PlacementState::Recognizing;
        }
    }

    pub(crate) fn reviewing_clip(&self, id: &str) -> bool {
        self.automatic.as_ref().is_some_and(|p| {
            matches!(
                p.state,
                PlacementState::Recognizing | PlacementState::Queued
            ) && p.clips.iter().any(|(clip, _)| clip.to_string() == id)
        })
    }

    // Only a listening worker owns the shared recognizer. Keep Work busy until
    // Ended so a cancelled worker cannot finish into a replacement's state.
    pub(super) fn abandon_placement(&mut self) -> bool {
        let active = self.active_drop();
        self.automatic = None;
        active && self.cancel_work()
    }

    // Returns whether the shared transcriber belongs to the abandoned job.
    pub(super) fn check_placement(&mut self, doc: &Model, captions_running: bool) -> bool {
        let Some(p) = &mut self.automatic else {
            return false;
        };
        if !captions_running
            && doc_view::showing(doc) == Some(p.sequence)
            && p.clips == transcript::clips(doc, p.sequence)
        {
            // Undoing just the captions leaves the same recording. Offer a
            // deliberate restore, never publish again merely because of Undo.
            if !protected(doc, p.sequence) {
                if p.state == PlacementState::Published {
                    p.state = PlacementState::Stopped;
                }
                return false;
            }
            if p.state == PlacementState::Published {
                return false;
            }
        }
        self.abandon_placement() && !captions_running
    }

    pub(super) fn finish_placement(&mut self, studio: &Studio) {
        if !self.active_drop()
            || self.work != Work::Idle
            || self.then_listen
            || self.stage(studio) != Stage::Heard
        {
            return;
        }
        if let Some(p) = &mut self.automatic {
            p.state = PlacementState::Queued;
            // Even a cache hit must wait until the drop gesture is committed.
            tell(
                crate::host::project_epoch(),
                TranscriptMsg::PublishPlacement,
            );
        }
    }

    // A continuous pass may recover speech missed by VAD. Keep unconfirmed
    // results available to review, but never auto-publish a music-only track.
    fn supported_speech(&self, doc: &Model) -> bool {
        let mut confirmed = BTreeMap::new();
        for (_, placed) in self.said() {
            let transcript::What::Word(i) = placed.spot.what else {
                continue;
            };
            let clip = placed.spot.clip;
            let supported = confirmed.entry(clip).or_insert(false);
            if *supported {
                continue;
            }
            let Some(cut) = doc
                .items
                .get(clip)
                .and_then(|item| concat_footage::edits::cut_of(item))
            else {
                return false;
            };
            let Some(known) = self.aligned.get(&(cut.media, cut.stream)) else {
                return false;
            };
            *supported = known
                .said
                .as_ref()
                .and_then(|said| said.words.get(i))
                .is_some_and(|word| voiced(&known.sound, word));
        }
        !confirmed.is_empty() && confirmed.values().all(|v| *v)
    }

    pub(super) fn publish_placement(&mut self, studio: &mut Studio) {
        let Some(p) = self
            .automatic
            .as_ref()
            .filter(|p| p.state == PlacementState::Queued)
        else {
            return;
        };
        if studio.captions.running || !p.current(studio.committed()) {
            self.automatic = None;
            return;
        }
        let sequence = p.sequence;
        self.open_review();
        self.stop_drop();
        // The page can be hidden while the message waits. Recheck the current
        // source windows and project words through the current clip time maps.
        self.refresh_sources(studio);
        self.lay(studio);
        if self.stage(studio) != Stage::Heard || self.split_pending() {
            return;
        }
        let script = self.automatic.as_mut().and_then(|p| p.script.take());
        let matched = if let Some(script) = script {
            let Some(rows) = manuscript::align(&self.rows, &script) else {
                studio.notify(&t("transcript.scriptMismatch"), false);
                return;
            };
            Some(rows)
        } else if self.supported_speech(studio.committed()) {
            None
        } else {
            self.message = if self.said().all(|(_, word)| word.text.trim().is_empty()) {
                t("transcript.nobodySpeaks")
            } else {
                t("transcript.listenFirst")
            };
            return;
        };
        let rows = matched.as_deref().unwrap_or(&self.rows);
        if let Some(command) =
            manuscript::publish(studio.committed(), sequence, rows, &self.caption_ends)
            && studio.apply(command).is_some()
        {
            if let Some(p) = &mut self.automatic {
                p.state = PlacementState::Published;
            }
            if matched.is_some() {
                self.match_script = true;
            }
            self.lay(studio);
            self.checked = self.invalid_indices();
            self.saving = seconds(self.strike(studio.committed()).saved());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc_view::bench::Bench;

    #[test]
    fn only_placing_first_audible_video_starts_quick_cut() {
        let mut b = Bench::new();
        let video = b.add_media("video", MediaKind::Video, 3.0);
        let sound = b.add_media("sound", MediaKind::Audio, 3.0);
        let still = b.add_media("still", MediaKind::Image, 3.0);
        let pane = TranscriptPane::default();
        let place = |media| Command::AddClipAtFirstFree {
            media,
            start: Tick::ZERO,
        };
        assert!(!pane.starts_placement(b.doc(), &place(sound)));
        assert!(!pane.starts_placement(b.doc(), &place(still)));
        assert!(pane.starts_placement(b.doc(), &place(video)));
        let lane = b.main_lane();
        let batch = Command::AddClipsInSequence {
            media: vec![video, video],
            start: Tick::ZERO,
            lane: Some(lane),
            ripple: false,
        };
        assert!(pane.starts_placement(b.doc(), &batch));
        b.add_clip(video, lane, 0.0);
        assert!(!pane.starts_placement(b.doc(), &batch));
        let sequence = doc_view::showing(b.doc()).unwrap();
        let pending = Placement {
            sequence,
            clips: transcript::clips(b.doc(), sequence),
            state: PlacementState::Recognizing,
            script: None,
        };
        assert!(pending.current(b.doc()));
        b.add_clip(video, lane, 3.0);
        assert!(!pending.current(b.doc()));
    }

    #[test]
    fn invalidated_drop_rejects_late_files_without_cancelling_other_captions() {
        let mut b = Bench::new();
        let video = b.add_media("speech", MediaKind::Video, 3.);
        let lane = b.main_lane();
        b.add_clip(video, lane, 0.);
        let sequence = doc_view::showing(b.doc()).unwrap();
        let clips = transcript::clips(b.doc(), sequence);
        let path = b.doc().media.get(video).unwrap().path.clone();
        b.add_clip(video, lane, 3.);
        for (work, running, stop) in [
            (Work::Recalling, false, false),
            (Work::Looking, false, false),
            (Work::Listening, false, true),
            (Work::Listening, true, false),
        ] {
            let mut pane = TranscriptPane {
                work,
                then_listen: true,
                automatic: Some(Placement {
                    sequence,
                    clips: clips.clone(),
                    state: PlacementState::Recognizing,
                    script: None,
                }),
                ..Default::default()
            };
            let job = Arc::clone(&pane.cancel);
            let result = || Found {
                job: Arc::clone(&job),
                source: clips[0].1,
                path: path.clone(),
                revision: Revision::of(Path::new(&path)),
                what: Learnt::Unheard,
            };
            assert_eq!(pane.check_placement(b.doc(), running), stop);
            assert!(job.load(Ordering::Relaxed));
            assert!(!pane.waits() && pane.automatic.is_none());
            assert_eq!(pane.work, work);
            assert!(!pane.accept(b.doc(), result()));
            pane.cancel = Arc::default();
            assert!(!pane.accept(b.doc(), result()));
            assert!(pane.paths.is_empty());
        }
    }

    #[test]
    fn failed_reads_wait_for_explicit_retry_and_keep_completed_sources() {
        let mut b = Bench::new();
        let lane = b.main_lane();
        for (name, at) in [("ok", 0.), ("retry", 3.)] {
            let video = b.add_media(name, MediaKind::Video, 3.);
            b.add_clip(video, lane, at);
        }
        let seq = doc_view::showing(b.doc()).unwrap();
        let clips = transcript::clips(b.doc(), seq);
        let (ok, failed) = (clips[0].1, clips[1].1);
        let mut pane = TranscriptPane::default();
        let heard = || Learnt::Known(cut_tests::speech_facts(&[1.]));
        pane.remember(ok, "ok".into(), None, heard());
        pane.remember(
            failed,
            "retry".into(),
            None,
            Learnt::Failed("unreadable".into()),
        );
        assert!(pane.pending_reads(b.doc()).is_empty());
        assert!(!pane.facts.contains_key(&failed));
        pane.retry_drop(None);
        assert_eq!(pane.pending_reads(b.doc()), [(failed, "retry".into())]);
        pane.remember(failed, "retry".into(), None, heard());
        assert!(pane.pending_reads(b.doc()).is_empty());
        assert_eq!(pane.facts.len(), 2);

        // A replacement at the same path invalidates even a failed read.
        let path = b.doc().media.get(failed.0).unwrap().path.clone();
        let stale = Revision::from(std::fs::metadata(std::env::current_exe().unwrap()).unwrap());
        pane.remember(failed, path, Some(stale), Learnt::Failed("offline".into()));
        pane.retain_sources(b.doc());
        assert!(!pane.paths.contains_key(&failed));
        assert!(pane.failed.is_empty());
    }

    #[test]
    fn queued_rows_follow_move_trim_and_speed_before_publication() {
        use concat_doc::commands::{ClipMove, Edge};
        use concat_doc::model::Speed;
        let mut b = Bench::new();
        let video = b.add_media("voice", MediaKind::Video, 4.);
        let item = b.add_clip(video, b.main_lane(), 0.);
        let seq = doc_view::showing(b.doc()).unwrap();
        let source = transcript::clips(b.doc(), seq)[0].1;
        let mut pane = TranscriptPane {
            facts: Facts::from([(source, cut_tests::speech_facts(&[1.]))]),
            ..Default::default()
        };
        pane.lay_document(b.doc(), None, None);
        for edit in [
            Command::MoveClips {
                moves: vec![ClipMove {
                    item,
                    start: doc_view::tick(5.),
                    lane: None,
                }],
            },
            Command::TrimClip {
                item,
                edge: Edge::Head,
                delta: TickDur::from_millis(500).unwrap(),
                ripple: true,
            },
            Command::SetClipSpeed {
                item,
                speed: Speed::new(2, 1).unwrap(),
                ripple: false,
            },
        ] {
            b.apply(&edit);
            pane.lay_document(b.doc(), None, None);
            assert!(pane.supported_speech(b.doc()));
            let command =
                manuscript::publish(b.doc(), seq, &pane.rows, &pane.caption_ends).unwrap();
            let (published, _) = made(&b.document, &command).unwrap();
            let caption = published
                .items
                .iter()
                .find(|(_, clip)| published.is_caption(clip))
                .unwrap()
                .1;
            let heard = caption.heard.unwrap();
            assert_eq!(heard.clip, item);
            assert_eq!(heard.from, doc_view::tick(1.));
        }
        Arc::make_mut(&mut pane.facts.get_mut(&source).unwrap().sound)
            .speech
            .clear();
        pane.lay_document(b.doc(), None, None);
        assert!(!pane.supported_speech(b.doc()));
    }

    #[test]
    fn cancelled_drop_retries_without_opening_review_or_publishing_late() {
        let mut b = Bench::new();
        let video = b.add_media("speech", MediaKind::Video, 3.0);
        let lane = b.main_lane();
        b.add_clip(video, lane, 0.0);
        let sequence = doc_view::showing(b.doc()).unwrap();
        let clips = transcript::clips(b.doc(), sequence);
        let id = clips[0].0.to_string();
        let mut pane = TranscriptPane {
            automatic: Some(Placement {
                sequence,
                clips,
                state: PlacementState::Recognizing,
                script: None,
            }),
            work: Work::Recalling,
            ..Default::default()
        };
        assert!(!pane.recognizing_drop());
        assert!(pane.reviewing_clip(&id));
        assert!(!pane.reviewing_clip("other"));
        pane.work = Work::Looking;
        assert!(pane.recognizing_drop());
        pane.work = Work::Listening;
        pane.stop_drop();
        assert!(!pane.recognizing_drop());
        assert!(!pane.active_drop());
        assert_eq!(pane.open_request, 0);
        pane.retry_drop(None);
        assert!(pane.recognizing_drop());
        pane.automatic.as_mut().unwrap().state = PlacementState::Queued;
        pane.stop_drop();
        assert!(matches!(
            pane.automatic.unwrap().state,
            PlacementState::Stopped
        ));
    }
}
