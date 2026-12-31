// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Jareer Abdullah

//! The edit as it is read: every word said on the timeline, in order, in
//! lines a person can follow, and the cut that taking some of them out is.
//!
//! It is the timeline's transcript and not a file's. Two clips of one
//! recording read on from each other, a sentence cut away is not in it,
//! and a word is where the edit plays it. So editing the text is editing
//! the video: a word struck is a stretch cut out.

use std::collections::BTreeMap;
use std::sync::Arc;

use concat_doc::commands::plays;
use concat_doc::model::{ItemId, LaneId, MediaId, Model, SequenceId, Take};
use concat_doc::{Tick, TickDur};

use crate::edits::{Cuts, Plan, cut_of, plan, window};
use crate::fillers::{Filler, Kind};
use crate::pauses::Pauses;
use crate::sound::Sound;
use crate::words::Said;

/// A candidate in source seconds. Masked voices must be reviewed individually.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct BackgroundGap {
    /// Start of the protected trim window in source seconds.
    pub start: f64,
    /// Exclusive end in source seconds.
    pub end: f64,
    /// Omit from automatic edits until the user explicitly selects this gap.
    pub review: bool,
}

/// What is known of one sound stream of a file.
#[derive(Clone, Debug)]
pub struct Known {
    /// How it sounds.
    pub sound: Arc<Sound>,
    /// Whole-file pause statistics, shared by repeated clips and layout passes.
    pub quiet: Arc<crate::pauses::Quiet>,
    /// What is said in it, once somebody asked.
    pub said: Option<Arc<Said>>,
    /// The fillers among that.
    pub fillers: Arc<[Filler]>,
    /// Verified gaps under continuous background sound, in source seconds.
    pub background_gaps: Arc<[BackgroundGap]>,
}

impl Known {
    /// Replacing the sound also invalidates the statistics from the old source.
    pub fn quiet(&self) -> Arc<crate::pauses::Quiet> {
        if self.quiet.matches(&self.sound) {
            Arc::clone(&self.quiet)
        } else {
            Arc::new(crate::pauses::Quiet::of(&self.sound))
        }
    }
}

/// A file's sound stream: what facts are known of.
pub type Source = (MediaId, Option<u32>);

/// Everything known of the files of an edit.
pub type Facts = BTreeMap<Source, Known>;

/// One thing said: which clip plays it, and what of its file it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Spot {
    /// The clip.
    pub clip: ItemId,
    /// What.
    pub what: What,
}

/// A word, or a sound no word was written for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum What {
    /// By its index among the file's words.
    Word(usize),
    /// By its index among the file's fillers.
    Sound(usize),
}

/// One thing said, where the edit plays it.
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    /// Which.
    pub spot: Spot,
    /// As written; empty for a sound.
    pub text: String,
    /// From here on the timeline...
    pub from: Tick,
    /// ...to here.
    pub to: Tick,
    /// Why it might go.
    pub filler: Option<Kind>,
}

/// A few words said on from one another by one voice.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// Never empty.
    pub words: Vec<Placed>,
}

impl Line {
    /// Where it begins.
    pub fn start(&self) -> Tick {
        self.words.first().map_or(Tick::ZERO, |word| word.from)
    }
}

/// A pause this long ends a line.
const PAUSE: f64 = 1.0;
/// A line this long ends at the next sentence's end, so a page is
/// paragraphs and not one block.
const FULL: usize = 18;
/// And this long, wherever it is.
const MOST: usize = 60;

/// The clips of a sequence that could say something: those that play a
/// file's sound forwards, in order of time.
pub fn clips(model: &Model, sequence: SequenceId) -> Vec<(ItemId, Source)> {
    let mut found = Vec::new();
    for (lane, _) in model.lanes.index().of(sequence) {
        if model.lanes.get(lane).is_none_or(|l| l.muted) {
            continue;
        }
        for (id, start, _) in model.items.index().on_lane(lane) {
            let Some(item) = model.items.get(id) else {
                continue;
            };
            let Some(cut) = cut_of(item) else {
                continue;
            };
            let sounds = !item.sound.muted
                && matches!(cut.take, Take::Whole | Take::Sound)
                && model.media.get(cut.media).is_some_and(|m| m.has_sound);
            if sounds {
                found.push((start, id, (cut.media, cut.stream)));
            }
        }
    }
    found.sort_by_key(|(start, id, _)| (*start, *id));
    found
        .into_iter()
        .map(|(_, id, source)| (id, source))
        .collect()
}

/// What is said on a sequence, line by line.
pub fn lines(model: &Model, sequence: SequenceId, facts: &Facts) -> Vec<Line> {
    let mut by_lane: BTreeMap<LaneId, Vec<Placed>> = BTreeMap::new();
    for (id, source) in clips(model, sequence) {
        let Some(item) = model.items.get(id) else {
            continue;
        };
        let Some(Known {
            said: Some(said),
            fillers,
            ..
        }) = facts.get(&source)
        else {
            continue;
        };
        let Some((from, to)) = window(item) else {
            continue;
        };
        let mut why: BTreeMap<usize, Kind> = BTreeMap::new();
        for filler in fillers.iter() {
            why.extend(filler.words.clone().map(|word| (word, filler.kind)));
        }
        let place = |start: f64, end: f64| {
            plays(
                item,
                Tick::from_display_seconds(start)?,
                Tick::from_display_seconds(end)?,
            )
        };
        // A word belongs to the clip that plays the middle of it.
        let shown = |start: f64, end: f64| (from..to).contains(&((start + end) / 2.0));
        let lane = by_lane.entry(item.lane).or_default();
        let first = said.words.partition_point(|word| word.end <= from);
        for (index, word) in said.words.iter().enumerate().skip(first) {
            if word.start >= to {
                break;
            }
            if shown(word.start, word.end)
                && let Some((from, to)) = place(word.start, said.until(index))
            {
                lane.push(Placed {
                    spot: Spot {
                        clip: id,
                        what: What::Word(index),
                    },
                    text: word.text.clone(),
                    from,
                    to,
                    filler: why.get(&index).copied(),
                });
            }
        }
        for (index, filler) in fillers.iter().enumerate() {
            if filler.words.is_empty()
                && shown(filler.cut.0, filler.cut.1)
                && let Some((from, to)) = place(filler.cut.0, filler.cut.1)
            {
                lane.push(Placed {
                    spot: Spot {
                        clip: id,
                        what: What::Sound(index),
                    },
                    text: String::new(),
                    from,
                    to,
                    filler: Some(filler.kind),
                });
            }
        }
    }
    let mut lines: Vec<Line> = by_lane.into_values().flat_map(broken).collect();
    lines.sort_by_key(Line::start);
    lines
}

/// One voice's words as lines.
fn broken(mut words: Vec<Placed>) -> Vec<Line> {
    words.sort_by_key(|word| word.from);
    let mut out: Vec<Line> = Vec::new();
    for word in words {
        let on = out.last_mut().filter(|line| {
            let Some(last) = line.words.last() else {
                return true;
            };
            let ended = last.text.ends_with(['.', '!', '?', '…', '。', '？', '！']);
            (word.from - last.to).display_seconds() < PAUSE
                && !(ended && line.words.len() >= FULL)
                && line.words.len() < MOST
        });
        match on {
            Some(line) => line.words.push(word),
            None => out.push(Line { words: vec![word] }),
        }
    }
    out
}

/// The cut that takes `gone` out of the edit.
pub fn strike(model: &Model, facts: &Facts, gone: &[Spot]) -> Plan {
    strike_with_captions(model, facts, gone, &[])
}

/// As `strike`, with caption items known to represent the selected speech.
pub fn strike_with_captions(
    model: &Model,
    facts: &Facts,
    gone: &[Spot],
    captions: &[ItemId],
) -> Plan {
    crate::edits::plan_with_followers(model, &word_cuts(model, facts, gone), captions)
}

/// Plan whole words together with clip-owned word fragments and approved
/// pauses. Protected timeline spans are excluded before joining and snapping.
pub fn strike_selection(
    model: &Model,
    facts: &Facts,
    gone: &[Spot],
    placed: &[(ItemId, (Tick, Tick))],
    protected: &[(Tick, Tick)],
) -> Plan {
    crate::edits::plan_selection(
        model,
        &word_cuts(model, facts, gone),
        placed,
        protected,
        &[],
    )
}

fn word_cuts(model: &Model, facts: &Facts, gone: &[Spot]) -> Vec<Cuts> {
    let mut by_clip: BTreeMap<ItemId, (Vec<usize>, Vec<usize>)> = BTreeMap::new();
    for spot in gone {
        let (words, sounds) = by_clip.entry(spot.clip).or_default();
        match spot.what {
            What::Word(index) => words.push(index),
            What::Sound(index) => sounds.push(index),
        }
    }
    by_clip
        .into_iter()
        .filter_map(|(clip, (words, sounds))| {
            let cut = cut_of(model.items.get(clip)?)?;
            let known = facts.get(&(cut.media, cut.stream))?;
            let mut source = known.said.as_ref()?.without(&words, &known.sound);
            source.extend(
                sounds
                    .iter()
                    .filter_map(|index| known.fillers.get(*index))
                    .map(|filler| filler.cut),
            );
            Some(Cuts { clip, source })
        })
        .collect()
}

/// The cut that takes the pauses out of a sequence's talking.
pub fn pauses(model: &Model, sequence: SequenceId, facts: &Facts, settings: &Pauses) -> Plan {
    let cuts: Vec<Cuts> = clips(model, sequence)
        .into_iter()
        .filter_map(|(clip, source)| {
            let quiet = facts.get(&source)?.quiet();
            // A clip nobody speaks in has no say: music under a talk does
            // not keep its pauses.
            quiet.level?;
            let (from, to) = window(model.items.get(clip)?)?;
            Some(Cuts {
                clip,
                source: settings.in_window(&quiet, from, to),
            })
        })
        .collect();
    plan(model, &cuts)
}

/// The fillers of the kinds `wanted` on a sequence.
pub fn fillers(lines: &[Line], wanted: &[Kind]) -> Vec<Spot> {
    lines
        .iter()
        .flat_map(|line| &line.words)
        .filter(|word| word.filler.is_some_and(|kind| wanted.contains(&kind)))
        .map(|word| word.spot)
        .collect()
}

/// The word being said at `at`, as its line and its place in it: the last
/// one begun, until well after it ended.
pub fn spoken_at(lines: &[Line], at: Tick) -> Option<(usize, usize)> {
    let line = lines
        .partition_point(|line| line.start() <= at)
        .checked_sub(1)?;
    let words = &lines[line].words;
    let word = words
        .partition_point(|word| word.from <= at)
        .checked_sub(1)?;
    let linger = TickDur::from_millis(400)?;
    (at < words[word].to + linger).then_some((line, word))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fillers;
    use crate::sound::LEVELS;
    use crate::words::Word;
    use concat_doc::commands::{Command, made};
    use concat_doc::model::{Media, MediaKind, Size};
    use concat_doc::{Document, TICKS_PER_SECOND, TickLen, TypedId};

    fn run<I: TypedId>(doc: &mut Document<Model>, command: Command) -> I {
        let (after, applied) = made(doc, &command).unwrap();
        *doc = after;
        applied.created.unwrap().typed().unwrap()
    }

    /// Ten seconds of talk on the timeline, a word every half second from
    /// the first second, and what is known of it.
    fn talk(text: &str) -> (Document<Model>, SequenceId, Facts) {
        let mut doc = Document::new();
        let sequence = run(&mut doc, Command::AddTimeline);
        let media: MediaId = run(
            &mut doc,
            Command::AddMedia {
                media: Media {
                    path: "talk.mp4".into(),
                    name: "talk.mp4".into(),
                    kind: MediaKind::Video,
                    length: TickLen::new(10 * TICKS_PER_SECOND),
                    size: Size::new(1920, 1080),
                    has_sound: true,
                    ..Media::default()
                },
            },
        );
        let _: ItemId = run(
            &mut doc,
            Command::AddClipAtFirstFree {
                media,
                start: Tick::ZERO,
            },
        );
        let words: Vec<Word> = text
            .split(' ')
            .enumerate()
            .filter(|(_, text)| *text != "_")
            .map(|(index, text)| Word {
                start: 1.0 + index as f64 * 0.5,
                end: 1.4 + index as f64 * 0.5,
                text: text.into(),
                confidence: 1.0,
                keyword: false,
            })
            .collect();
        // As loud as talking where a word is, and a quiet room between.
        let mut levels = vec![-60; 10 * LEVELS];
        for word in &words {
            let at = |seconds: f64| (seconds * LEVELS as f64).round() as usize;
            levels[at(word.start)..at(word.end)].fill(-20);
        }
        let sound = Sound {
            seconds: 10.0,
            levels,
            speech: words.iter().map(|word| (word.start, word.end)).collect(),
        };
        let said = Said {
            heard: vec![(0.0, 10.0)],
            words,
            exact: true,
        };
        let known = Known {
            quiet: Default::default(),
            background_gaps: Default::default(),
            fillers: fillers::find(&said, &sound, None).into(),
            sound: Arc::new(sound),
            said: Some(Arc::new(said)),
        };
        (doc, sequence, [((media, None), known)].into())
    }

    fn text(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|line| {
                let words: Vec<&str> = line.words.iter().map(|w| w.text.as_str()).collect();
                words.join(" ")
            })
            .collect()
    }

    #[test]
    fn muted_clips_and_lanes_do_not_repeat_cached_speech() {
        let (mut doc, seq, facts) = talk("once");
        let (id, (media, _)) = clips(doc.tables(), seq)[0];
        let overlay: ItemId = run(
            &mut doc,
            Command::AddClipAtFirstFree {
                media,
                start: Tick::ZERO,
            },
        );
        let lane = doc.tables().items.get(overlay).unwrap().lane;
        for (item_mute, lane_mute) in [(true, false), (false, true), (false, false)] {
            let mut d = doc.begin("Mix", concat_doc::Origin(0));
            d.items
                .update(overlay, |i| i.sound.muted = item_mute)
                .unwrap();
            d.lanes.update(lane, |l| l.muted = lane_mute).unwrap();
            doc = d.commit().unwrap().into_document();
            let heard = lines(doc.tables(), seq, &facts);
            if item_mute || lane_mute {
                assert_eq!(text(&heard), ["once"]);
                assert_eq!(heard[0].words[0].spot.clip, id);
            } else {
                assert_eq!(text(&heard), ["once", "once"]);
            }
        }
    }

    #[test]
    fn a_word_struck_is_gone_from_the_video_and_the_text_reads_on() {
        let (mut doc, sequence, facts) = talk("we um should go home now");
        let before = lines(doc.tables(), sequence, &facts);
        assert_eq!(text(&before), ["we um should go home now"]);
        let gone = super::fillers(&before, &[Kind::Hesitation]);
        assert_eq!(gone.len(), 1);
        let plan = strike(doc.tables(), &facts, &gone);
        assert!(
            (plan.saved().display_seconds() - 0.5).abs() < 0.07,
            "{plan:?}"
        );
        (doc, _) = made(&doc, &plan.command().unwrap()).unwrap();
        let after = lines(doc.tables(), sequence, &facts);
        assert_eq!(text(&after), ["we should go home now"]);
        let clips: std::collections::BTreeSet<ItemId> =
            after[0].words.iter().map(|word| word.spot.clip).collect();
        assert_eq!(clips.len(), 2);
        // The words of the second piece, struck by where they are now.
        let gone: Vec<Spot> = after[0].words[3..].iter().map(|word| word.spot).collect();
        let plan = strike(doc.tables(), &facts, &gone);
        (doc, _) = made(&doc, &plan.command().unwrap()).unwrap();
        assert_eq!(
            text(&lines(doc.tables(), sequence, &facts)),
            ["we should go"]
        );
    }

    #[test]
    fn a_long_pause_begins_a_line_and_is_cut() {
        let (mut doc, sequence, facts) = talk("one two _ _ _ _ three four");
        let before = lines(doc.tables(), sequence, &facts);
        assert_eq!(text(&before), ["one two", "three four"]);
        let settings = Pauses {
            shortest: 0.5,
            keep: 0.1,
        };
        let plan = pauses(doc.tables(), sequence, &facts, &settings);
        // Before the first word, between, and after the last.
        assert_eq!(plan.spans.len(), 3);
        (doc, _) = made(&doc, &plan.command().unwrap()).unwrap();
        assert_eq!(
            text(&lines(doc.tables(), sequence, &facts)),
            ["one two three four"]
        );
        assert!(
            pauses(doc.tables(), sequence, &facts, &settings)
                .command()
                .is_none(),
            "nothing is left to cut"
        );
    }

    #[test]
    fn the_word_being_said_is_found() {
        let (doc, sequence, facts) = talk("one two _ _ _ _ three");
        let lines = lines(doc.tables(), sequence, &facts);
        let at = |s: f64| spoken_at(&lines, Tick::from_display_seconds(s).unwrap());
        assert_eq!(at(0.5), None);
        assert_eq!(at(1.2), Some((0, 0)));
        assert_eq!(at(1.6), Some((0, 1)));
        assert_eq!(at(3.0), None, "a pause");
        assert_eq!(at(4.1), Some((1, 0)));
    }
}
