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
        self.then_listen = model(studio).is_some();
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

    pub(super) fn check_placement(&mut self, studio: &Studio) {
        // Undoing just the captions leaves the same recording. Offer a
        // deliberate restore, never publish again merely because of Undo.
        if let Some(p) = &mut self.automatic
            && p.state == PlacementState::Published
            && !studio.captions.running
            && doc_view::showing(studio.committed()) == Some(p.sequence)
            && p.clips == transcript::clips(studio.committed(), p.sequence)
        {
            if !protected(studio.committed(), p.sequence) {
                p.state = PlacementState::Stopped;
            }
            return;
        }
        if self
            .automatic
            .as_ref()
            .is_some_and(|p| studio.captions.running || !p.current(studio.committed()))
        {
            self.automatic = None;
            self.then_listen = false;
        }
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

    pub(super) fn publish_placement(&mut self, studio: &mut Studio) {
        if !self
            .automatic
            .as_ref()
            .is_some_and(|p| p.state == PlacementState::Queued)
        {
            return;
        }
        let Some(mut p) = self.automatic.take() else {
            return;
        };
        if studio.captions.running || !p.current(studio.committed()) {
            return;
        }
        self.open_review();
        if !p.clips.iter().all(|(_, src)| self.facts.contains_key(src)) {
            return;
        }
        let matched = if let Some(script) = p.script.take() {
            let Some(rows) = manuscript::align(&self.rows, &script) else {
                p.state = PlacementState::Stopped;
                self.automatic = Some(p);
                studio.notify(&crate::i18n::t("transcript.scriptMismatch"), false);
                return;
            };
            Some(rows)
        } else {
            None
        };
        let rows = matched.as_deref().unwrap_or(&self.rows);
        if let Some(command) =
            manuscript::publish(studio.committed(), p.sequence, rows, &self.caption_ends)
            && studio.apply(command).is_some()
        {
            p.state = PlacementState::Published;
            self.automatic = Some(p);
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
    fn cancelled_drop_retries_without_opening_review_or_publishing_late() {
        let mut b = Bench::new();
        let video = b.add_media("speech", MediaKind::Video, 3.0);
        let lane = b.main_lane();
        b.add_clip(video, lane, 0.0);
        let sequence = doc_view::showing(b.doc()).unwrap();
        let clips = transcript::clips(b.doc(), sequence);
        let id = clips[0].0.to_string();
        let mut pane = TranscriptPane::default();
        pane.automatic = Some(Placement {
            sequence,
            clips,
            state: PlacementState::Recognizing,
            script: None,
        });
        pane.work = Work::Recalling;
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
