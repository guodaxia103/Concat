// SPDX-License-Identifier: AGPL-3.0-or-later

//! Start quick cut on the first talking video, never on opening an existing edit.

use super::*;
use concat_doc::model::{MediaId, MediaKind};

pub(super) struct Placement {
    sequence: SequenceId,
    clips: Vec<(ItemId, Source)>,
    queued: bool,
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
        self.open_request = self.open_request.wrapping_add(1);
        self.automatic = Some(Placement {
            sequence,
            clips,
            queued: false,
        });
        // Never start a model download on a drop.
        self.then_listen = model(studio).is_some();
    }

    pub(super) fn check_placement(&mut self, studio: &Studio) {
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
        if self.automatic.is_none()
            || self.work != Work::Idle
            || self.then_listen
            || self.stage(studio) != Stage::Heard
        {
            return;
        }
        if let Some(p) = &mut self.automatic
            && !p.queued
        {
            p.queued = true;
            // Even a cache hit must wait until the drop gesture is committed.
            tell(
                crate::host::project_epoch(),
                TranscriptMsg::PublishPlacement,
            );
        }
    }

    pub(super) fn publish_placement(&mut self, studio: &mut Studio) {
        if !self.automatic.as_ref().is_some_and(|p| p.queued) {
            return;
        }
        let Some(p) = self.automatic.take() else {
            return;
        };
        if studio.captions.running
            || !p.current(studio.committed())
            || !p.clips.iter().all(|(_, src)| self.facts.contains_key(src))
        {
            return;
        }
        if let Some(command) = manuscript::publish(studio.committed(), p.sequence, &self.rows)
            && studio.apply(command).is_some()
        {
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
            queued: false,
        };
        assert!(pending.current(b.doc()));
        b.add_clip(video, lane, 3.0);
        assert!(!pending.current(b.doc()));
    }
}
