// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Jareer Abdullah

//! The library's Transcript page: everything said on the timeline as text,
//! and the edits made by it. Words taken out of the text are taken out of
//! the video; pauses and fillers go together, each in one undo step.
//!
//! What a file sounds like and what is said in it are facts about the
//! file, kept by `concat-footage`: found once by a worker here, and read
//! from there ever after. Opening the page shows what is known already and
//! works nothing out: hearing an hour of sound through is a minute of the
//! processor's. The first talking video placed on a fresh timeline can also
//! request these same local workers and publish their result.

mod alignment;
mod automatic;
mod background;
#[cfg(test)]
mod cut_tests;
mod invalid;
mod manuscript;
mod review;
mod sentences;
mod timing;

pub(crate) use manuscript::review_lane;
pub(crate) use timing::timestamp;

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use concat_core::Halt;
use concat_doc::commands::{Command, Cue, made};
use concat_doc::model::{CaptionLook, ItemId, Model, SequenceId};
use concat_doc::{Document, Tick, TickDur};
use concat_footage::edits::{Plan, seconds, window};
use concat_footage::fillers::{self, Kind};
use concat_footage::moments::{self, Lengths, Moment};
use concat_footage::pauses::Pauses;
use concat_footage::people::People;
use concat_footage::reframe;
use concat_footage::shots::Shots;
use concat_footage::sound::Sound;
use concat_footage::store::Revision;
use concat_footage::transcript::{self, Facts, Known, Line, Placed, Source};
use concat_footage::words::{Listener, Said, Word};
use concat_speech::JobStage;
use concat_speech::transcribe::{TranscribeRequest, hearing};

use crate::doc_view;
use crate::host::{deliver_then, spawn_long_in_project};
use crate::i18n::{t, tf};
use crate::panes::Msg;
use crate::panes::settings::{SettingsMsg, installed};
use crate::studio::Studio;

/// Everything that can happen to the Transcript page.
#[derive(Debug)]
pub enum TranscriptMsg {
    /// The page came into view, or left it.
    Shown(bool),
    /// Row in the language list, as the Captions page counts them.
    LanguageChanged(i32),
    /// Fetch what hears the words.
    Download,
    /// Listen for the words not heard yet.
    Listen,
    /// Find the pauses, and nothing more.
    FindPauses,
    /// Stop listening. What was heard by then is kept.
    Cancel,
    /// What a worker found out about one file.
    Found(Box<Found>),
    /// How far the listening is, and where its step under way ends.
    Progress(f32, f32),
    /// A worker is done with the files it was given.
    Ended(Result<(), Halt>),
    /// Place captions after returning from the original drag gesture.
    PublishPlacement,
    /// The shortest pause taken out, in seconds.
    ShortestChanged(f64),
    /// Every pause taken out.
    CutPauses,
    /// A kind of filler ticked, or not: its place in [`KINDS`].
    KindToggled(usize),
    /// Every filler of the kinds ticked taken out.
    CutFillers,
    /// A word pressed; with `extend`, the selection reaches to it.
    Pressed {
        /// Its line.
        line: usize,
        /// Its place in the line.
        word: usize,
        /// Shift was held.
        extend: bool,
    },
    /// The pointer dragged over a word.
    Dragged {
        /// Its line.
        line: usize,
        /// Its place in the line.
        word: usize,
    },
    /// Toggle one row without extending the selection across other rows.
    ToggleRow(usize),
    /// Select or deselect the pause rows.
    SelectPauses,
    /// Navigate without changing deletion targets.
    SeekRow(usize),
    /// Every word selected.
    SelectAll,
    /// Nothing selected.
    SelectNone,
    /// The selection taken out.
    CutSelected,
    /// Words to find.
    Find(String),
    /// The next place they are said, or the one before.
    FindNext(bool),
    /// Explicit manuscript review operations, separate from destructive cuts.
    ToolbarAction(usize, usize, usize, String),
    /// How long the shorts offered are: a place in [`LENGTHS`].
    ShortLength(usize),
    /// The frame they are made in: a place in [`FRAMES`], or past it for
    /// the timeline's own.
    ShortFrame(usize),
    /// Captions on them, or not.
    ShortCaptions,
    /// A short offered, chosen: its words selected, the playhead there.
    ShortChosen(usize),
    /// A short offered, made.
    MakeOffered(usize),
    /// The selection made a short of.
    MakeShort,
    /// Every short offered, made.
    MakeShorts,
    /// How far the looking for people is.
    Framing(f32),
    /// What was found of who is in the shorts asked for.
    Framed(Result<Pictured, Halt>),
    /// Stop looking, and make no short.
    CancelFraming,
}

/// A stretch of a file's picture: the file, and from where to where in
/// thousandths of its seconds.
type Seen = (String, i64, i64);

/// Who is in the stretches looked at, and where those are cut.
pub type Pictured = BTreeMap<Seen, (People, Shots)>;

/// Shorts asked for, while the people in them are looked for.
struct Asked {
    /// The edits that make them.
    commands: Vec<Command>,
    cancel: Arc<AtomicBool>,
    /// How much was looked at.
    progress: f32,
}

/// The lengths the shorts offered may have, in seconds.
pub const LENGTHS: [Lengths; 3] = [
    Lengths {
        least: 12.0,
        most: 30.0,
    },
    Lengths {
        least: 30.0,
        most: 60.0,
    },
    Lengths {
        least: 60.0,
        most: 90.0,
    },
];

/// The frames a short is made in: what phones show whole.
pub const FRAMES: [(u32, u32); 3] = [(1080, 1920), (1080, 1350), (1080, 1080)];

/// The most shorts offered at once: the best of them. Further down the
/// list nothing stands out, and it is not read.
const OFFERED: usize = 12;

/// What a worker found out about one file's sound.
#[derive(Debug)]
pub struct Found {
    job: Arc<AtomicBool>,
    source: Source,
    path: String,
    revision: Option<Revision>,
    what: Learnt,
}

/// What a worker learnt of a file.
#[derive(Debug)]
enum Learnt {
    /// All there is to know.
    Known(Known),
    /// Nobody heard it yet, and the worker was not asked to.
    Unheard,
    /// Keep the read error until this source is retried.
    Failed(String),
}

/// The fillers the page offers, in its order.
pub const KINDS: [Kind; 3] = [Kind::Hesitation, Kind::Repeat, Kind::Phrase];

/// One piece of a line as the page lays it out.
#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    /// A word, or a sound no word was written for.
    Said(Placed),
    /// A pause, and the part of it that goes when it is cut.
    Pause((Tick, Tick)),
}

impl Piece {
    fn from(&self) -> Tick {
        match self {
            Piece::Said(word) => word.from,
            Piece::Pause((from, _)) => *from,
        }
    }

    fn to(&self) -> Tick {
        match self {
            Piece::Said(word) => word.to,
            Piece::Pause((_, to)) => *to,
        }
    }
}

/// A line of the page.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// Where it starts.
    pub at: Tick,
    /// What is in it.
    pub pieces: Vec<Piece>,
    /// Character offsets, never byte offsets.
    pub(crate) marks: BTreeSet<usize>,
}

/// A place in the text: a line, and a piece in it.
type Place = (usize, usize);

/// A file with sound on the timeline that was not listened to yet.
struct Unheard {
    revision: Option<Revision>,
    source: Source,
    path: String,
    sound: Arc<Sound>,
    /// The stretches of it in use, in its own seconds.
    windows: Vec<(f64, f64)>,
    /// How many seconds of them are still to be listened to.
    left: f64,
}

/// What the page's workers are at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Work {
    /// Nothing.
    #[default]
    Idle,
    /// Reading what the store knows of each file.
    Recalling,
    /// Finding what each file sounds like.
    Looking,
    /// Listening for words.
    Listening,
}

/// What the page has to offer, as it shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// No clip has sound.
    Silent = 0,
    /// Finding the pauses.
    Looking = 1,
    /// Nothing is installed that hears words.
    NoModel = 2,
    /// It is being fetched.
    Fetching = 3,
    /// Words are there to be listened for.
    Ready = 4,
    /// Listening.
    Listening = 5,
    /// Everything was heard.
    Heard = 6,
}

/// The page's state.
pub struct TranscriptPane {
    /// The page is up.
    pub shown: bool,
    /// Open quick cut when the result or a required user action is ready.
    pub open_request: i32,
    automatic: Option<automatic::Placement>,
    recognition: Option<(String, Option<String>)>,
    facts: Facts,
    aligned: Facts,
    review: review::Review,
    // Only reinstate suggested checks on a return to the exact uncut rows.
    before_cut: Option<review::CutReview>,
    removed: review::RemovedRows,
    hints: Vec<sentences::Hint>,
    caption_ends: BTreeMap<Tick, Tick>,
    pub match_script: bool,
    /// Every attempted read, including failures. A replaced file can be retried.
    paths: BTreeMap<Source, (String, Option<Revision>)>,
    /// Failed reads remain unheard. Only a deliberate retry schedules them again.
    failed: BTreeMap<Source, String>,
    work: Work,
    cancel: Arc<AtomicBool>,
    /// Listen as soon as the model is here: it was fetched to.
    then_listen: bool,
    /// How far the listening is, and where its step ends.
    pub progress: (f32, f32),
    /// Why the last listening failed, when it did.
    pub message: String,
    settings: Pauses,
    /// The kinds of filler ticked, as [`KINDS`] orders them. A phrase may
    /// be meant, so it is ticked by the person.
    pub kinds: [bool; 3],
    /// The lines as said, and as the page lays them out.
    lines: Vec<Line>,
    pub rows: Vec<Row>,
    /// Counts the changes of `rows`: the window lays them out again when
    /// it moves.
    pub laid: u64,
    /// What taking every pause out would do, and every filler ticked.
    pauses: Option<Plan>,
    review_pauses: Option<Plan>,
    review_repeats: BTreeSet<transcript::Spot>,
    fillers: Option<Plan>,
    /// How many fillers there are of each kind.
    pub counts: [usize; 3],
    selected: Option<(Place, Place)>,
    /// Explicitly checked, possibly disjoint rows.
    pub checked: BTreeSet<usize>,
    /// How much shorter taking the selection out leaves the video, in
    /// seconds.
    pub saving: f64,
    /// The timeline the text is of, and how many times it was another.
    of: Option<SequenceId>,
    pub turned: i32,
    /// The shorts offered, the best first, and how they are made.
    pub shorts: Vec<Moment>,
    pub short_length: usize,
    pub short_frame: usize,
    pub short_captions: bool,
    asked: Option<Asked>,
    /// The words to find, where they are, and the one gone to.
    query: String,
    finds: Vec<(Place, Place)>,
    find: usize,
}

impl Default for TranscriptPane {
    fn default() -> Self {
        TranscriptPane {
            shown: false,
            open_request: 0,
            automatic: None,
            recognition: None,
            facts: Facts::new(),
            aligned: Facts::new(),
            review: review::Review::default(),
            before_cut: None,
            removed: Default::default(),
            hints: Vec::new(),
            caption_ends: BTreeMap::new(),
            match_script: true,
            paths: BTreeMap::new(),
            failed: BTreeMap::new(),
            work: Work::Idle,
            cancel: Arc::default(),
            then_listen: false,
            progress: (0.0, 0.0),
            message: String::new(),
            settings: Pauses {
                shortest: 0.4,
                ..Pauses::default()
            },
            kinds: [true, true, false],
            lines: Vec::new(),
            rows: Vec::new(),
            laid: 0,
            pauses: None,
            review_pauses: None,
            review_repeats: BTreeSet::new(),
            fillers: None,
            counts: [0; 3],
            selected: None,
            checked: BTreeSet::new(),
            saving: 0.0,
            of: None,
            turned: 0,
            shorts: Vec::new(),
            short_length: 1,
            short_frame: 0,
            short_captions: true,
            asked: None,
            query: String::new(),
            finds: Vec::new(),
            find: 0,
        }
    }
}

impl TranscriptPane {
    /// Applies one message.
    pub fn update(&mut self, msg: TranscriptMsg, studio: &mut Studio) {
        let before = self.selected;
        let toggled = matches!(
            msg,
            TranscriptMsg::ToggleRow(_) | TranscriptMsg::SelectPauses
        );
        let was_empty = self.checked.is_empty();
        if matches!(
            msg,
            TranscriptMsg::SelectNone
                | TranscriptMsg::SelectAll
                | TranscriptMsg::Pressed { .. }
                | TranscriptMsg::ShortChosen(_)
        ) {
            self.checked.clear();
        }
        self.take(msg, studio);
        if self.selected != before || toggled || was_empty != self.checked.is_empty() {
            self.saving = if self.checked.is_empty() && self.selected.is_none() {
                0.0
            } else {
                seconds(self.strike(studio.committed()).saved())
            };
        }
    }

    fn take(&mut self, msg: TranscriptMsg, studio: &mut Studio) {
        match msg {
            TranscriptMsg::Shown(shown) => {
                self.shown = shown;
                self.follow(studio);
            }
            TranscriptMsg::LanguageChanged(index) => {
                let language = crate::panes::captions::language_at(index);
                studio.prefs.caption_language = language.clone();
                studio.captions.language = language;
                studio.prefs.save(&studio.host.dirs);
                // Another language's words are another fact of each file.
                self.paths.clear();
                self.facts.clear();
                self.follow(studio);
            }
            TranscriptMsg::Download => {
                self.retry_drop(None);
                self.then_listen = true;
                let id = best_model(studio).to_owned();
                studio.handle(Msg::Settings(SettingsMsg::ModelDownload(id)));
            }
            TranscriptMsg::Listen => {
                self.retry_drop(None);
                self.refresh_sources(studio);
                let retry_empty = self.stage(studio) == Stage::Heard
                    && self.said().all(|(_, w)| w.text.trim().is_empty());
                self.then_listen = !retry_empty;
                if retry_empty {
                    self.listen(studio, true);
                }
                self.follow(studio);
            }
            TranscriptMsg::FindPauses => {
                self.failed.clear();
                self.hear(studio);
            }
            TranscriptMsg::Cancel => {
                self.stop_drop();
                if self.cancel_work() && !studio.captions.running {
                    studio.host.transcriber.cancel();
                }
            }
            TranscriptMsg::Found(found) => {
                if self.accept(studio.committed(), *found) && self.shown {
                    self.lay(studio);
                }
            }
            TranscriptMsg::Progress(done, next) => {
                if !self.cancel.load(Ordering::Relaxed) {
                    self.progress = (done, next);
                }
            }
            TranscriptMsg::PublishPlacement => self.publish_placement(studio),
            TranscriptMsg::Ended(result) => {
                self.work = Work::Idle;
                if self.cancel.load(Ordering::Relaxed) {
                    self.follow(studio);
                    return;
                }
                if result.is_err() && self.active_drop() {
                    self.stop_drop();
                    self.then_listen = false;
                    if matches!(result, Err(Halt::Failed(_))) {
                        self.open_review();
                    }
                }
                if let Err(Halt::Failed(error)) = result {
                    log::warn!("transcript: not everything was heard: {error}");
                    self.message = error;
                }
                // What was put on the timeline meanwhile.
                self.follow(studio);
            }
            TranscriptMsg::ShortestChanged(shortest) => {
                self.settings.shortest = shortest.clamp(0.2, 3.0);
                self.lay(studio);
            }
            TranscriptMsg::CutPauses => {
                let plan = self.pauses.clone();
                self.make(plan, studio);
            }
            TranscriptMsg::KindToggled(kind) => {
                if let Some(on) = self.kinds.get_mut(kind) {
                    *on = !*on;
                }
                self.lay(studio);
            }
            TranscriptMsg::CutFillers => {
                let plan = self.fillers.take();
                self.make(plan, studio);
            }
            TranscriptMsg::Pressed { line, word, extend } => {
                let Some(piece) = self.piece((line, word)) else {
                    return;
                };
                let at = doc_view::secs(match piece {
                    Piece::Pause(_) => self.display_start(&self.rows[line]),
                    Piece::Said(_) => piece.from(),
                }) as f32;
                match &mut self.selected {
                    Some((_, head)) if extend => *head = (line, word),
                    _ => {
                        self.selected = Some(((line, word), (line, word)));
                        studio.seek(at);
                    }
                }
            }
            TranscriptMsg::Dragged { line, word } => {
                if self.piece((line, word)).is_some()
                    && let Some((_, head)) = &mut self.selected
                {
                    *head = (line, word);
                }
            }
            TranscriptMsg::SeekRow(index) => {
                if let Some(row) = self.rows.get(index) {
                    self.show_caption(studio, row, row.at, None);
                }
            }
            TranscriptMsg::ToggleRow(index) => {
                if index < self.rows.len() {
                    self.toggle_row(index);
                }
            }
            TranscriptMsg::SelectPauses => {
                self.selected = None;
                let candidates = self.invalid_indices();
                if candidates.is_subset(&self.checked) {
                    self.checked.retain(|i| !candidates.contains(i));
                } else {
                    self.checked.extend(candidates);
                }
            }
            TranscriptMsg::SelectAll => {
                self.selected = self.rows.last().map(|row| {
                    (
                        (0, 0),
                        (self.rows.len() - 1, row.pieces.len().saturating_sub(1)),
                    )
                });
            }
            TranscriptMsg::SelectNone => self.selected = None,
            TranscriptMsg::CutSelected => {
                let plan = self.strike(studio.committed());
                let at = plan.spans.first().map(|(from, _)| *from);
                if self.make(Some(plan), studio)
                    && let Some(at) = at
                {
                    studio.seek(doc_view::secs(at) as f32);
                }
            }
            TranscriptMsg::Find(query) => {
                self.start_search(query);
                self.go_to_find(studio);
            }
            TranscriptMsg::FindNext(forward) => {
                let count = self.finds.len();
                if count > 0 {
                    let step = if forward { 1 } else { count - 1 };
                    self.find = (self.find + step) % count;
                    self.go_to_find(studio);
                }
            }
            TranscriptMsg::ToolbarAction(8, _, _, input) if self.stopped_drop() => {
                self.retry_drop(Some(input));
                self.then_listen = true;
                self.follow(studio);
            }
            TranscriptMsg::ToolbarAction(action, line, word, input) => {
                self.review_action(action, line, word, input, studio);
            }
            TranscriptMsg::ShortLength(length) => {
                self.short_length = length.min(LENGTHS.len() - 1);
                self.lay(studio);
            }
            TranscriptMsg::ShortFrame(frame) => self.short_frame = frame.min(FRAMES.len()),
            TranscriptMsg::ShortCaptions => self.short_captions = !self.short_captions,
            TranscriptMsg::ShortChosen(index) => {
                if let Some(short) = self.shorts.get(index) {
                    let (from, to) = (short.from, short.to);
                    self.selected = self.said_in(from, to);
                    studio.seek(doc_view::secs(from) as f32);
                }
            }
            TranscriptMsg::MakeOffered(index) => {
                let short = self.shorts.get(index).cloned();
                self.make_shorts(short.as_slice(), studio);
            }
            TranscriptMsg::MakeShort => {
                let short = self.selected_moment();
                self.make_shorts(short.as_slice(), studio);
            }
            TranscriptMsg::MakeShorts => {
                // In the order they are said, so their tabs are too.
                let mut shorts = self.shorts.clone();
                shorts.sort_by_key(|short| short.from);
                self.make_shorts(&shorts, studio);
            }
            TranscriptMsg::Framing(done) => {
                if let Some(asked) = &mut self.asked {
                    asked.progress = done;
                }
            }
            TranscriptMsg::Framed(found) => {
                let Some(asked) = self.asked.take() else {
                    return;
                };
                let found = match found {
                    Ok(found) => found,
                    Err(Halt::Cancelled) => return,
                    Err(Halt::Failed(error)) => {
                        log::warn!("transcript: the shorts are framed from the middle: {error}");
                        Pictured::new()
                    }
                };
                self.make_framed(asked.commands, &found, studio);
            }
            TranscriptMsg::CancelFraming => {
                if let Some(asked) = self.asked.take() {
                    asked.cancel.store(true, Ordering::Relaxed);
                }
            }
        }
    }

    /// The first word and the last said from `from` to `to`.
    fn said_in(&self, from: Tick, to: Tick) -> Option<(Place, Place)> {
        let mut places = self
            .said()
            .filter(|(_, word)| word.from >= from && word.to <= to)
            .map(|(place, _)| place);
        let first = places.next()?;
        Some((first, places.last().unwrap_or(first)))
    }

    /// Every word of the text with its place, in order.
    fn said(&self) -> impl Iterator<Item = (Place, &Placed)> {
        self.rows.iter().enumerate().flat_map(|(line, row)| {
            row.pieces
                .iter()
                .enumerate()
                .filter_map(move |(word, piece)| match piece {
                    Piece::Said(said) => Some(((line, word), said)),
                    Piece::Pause(_) => None,
                })
        })
    }

    /// The selection as a moment: from its first word to its last, with a
    /// breath either side. One of those offered is that one.
    fn selected_moment(&self) -> Option<Moment> {
        let range = self.selected_range()?;
        if let Some(short) = self
            .shorts
            .iter()
            .find(|short| self.said_in(short.from, short.to) == Some(range))
        {
            return Some(short.clone());
        }
        let within = |place: &Place| (range.0..=range.1).contains(place);
        let mut words = self.said().filter(|(place, _)| within(place));
        let (first, opening) = words.next()?;
        let (last, closing) = words.last().unwrap_or((first, opening));
        let before = self.said().take_while(|(place, _)| *place < first).last();
        let after = self.said().find(|(place, _)| *place > last);
        let (from, to) = moments::aired(
            (opening.from, closing.to),
            before.map(|(_, word)| word.to),
            after.map(|(_, word)| word.from),
        );
        let said = self.said().filter(|(place, _)| within(place));
        Some(Moment {
            from,
            to,
            title: moments::title(said.map(|(_, word)| &*word.text)),
            weight: 0.0,
        })
    }

    /// Makes each of `shorts` a timeline of its own. In a frame that shows
    /// less than the picture, the people in it are looked for first.
    fn make_shorts(&mut self, shorts: &[Moment], studio: &mut Studio) {
        let Some(sequence) = doc_view::showing(studio.committed()) else {
            return;
        };
        let size = FRAMES.get(self.short_frame).and_then(|(width, height)| {
            Some((NonZeroU32::new(*width)?, NonZeroU32::new(*height)?))
        });
        let commands: Vec<Command> = shorts
            .iter()
            .map(|short| Command::ExcerptTimeline {
                sequence,
                span: Some((short.from, short.to)),
                name: short.title.clone(),
                size,
                captions: self.captions_for(short, studio),
            })
            .collect();
        if commands.is_empty() || self.asked.is_some() {
            return;
        }
        let wanted: BTreeSet<Seen> = studio
            .session
            .as_ref()
            .and_then(|session| shorts_of(&session.document(), &commands))
            .map(|(after, shorts)| {
                shorts
                    .iter()
                    .flat_map(|short| reframe::overflowing(after.tables(), *short))
                    .map(|clip| seen(&clip))
                    .collect()
            })
            .unwrap_or_default();
        if wanted.is_empty() {
            self.make_framed(commands, &Pictured::new(), studio);
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.asked = Some(Asked {
            commands,
            cancel: Arc::clone(&cancel),
            progress: 0.0,
        });
        let dirs = studio.host.dirs.clone();
        let epoch = crate::host::project_epoch();
        spawn_long_in_project(
            move || pictured(&dirs, wanted, &cancel, epoch),
            |studio, _, _, found| {
                studio.handle(Msg::Transcript(TranscriptMsg::Framed(found)));
            },
        );
    }

    /// Makes the shorts with the people found in them kept in the frame,
    /// all in one step, and shows the first.
    fn make_framed(&mut self, mut commands: Vec<Command>, found: &Pictured, studio: &mut Studio) {
        let count = commands.len();
        if !found.is_empty()
            && let Some(session) = studio.session.as_ref()
            && let Some((after, shorts)) = shorts_of(&session.document(), &commands)
        {
            let after = after.tables();
            for clip in shorts
                .iter()
                .flat_map(|short| reframe::overflowing(after, *short))
            {
                if let Some((people, shots)) = found.get(&seen(&clip)) {
                    commands.extend(reframe::command(after, clip.clip, shots, people));
                }
            }
        }
        let before = studio.committed().view.tabs.len();
        log::info!("transcript: {count} shorts made");
        let _told = crate::studio::Asked::told();
        if studio.apply(Command::Batch { commands }).is_none() {
            return;
        }
        studio.selection.clear();
        self.selected = None;
        if count > 1
            && let Some(first) = studio.committed().view.tabs.get(before).copied()
        {
            studio.apply(Command::SelectTimeline { sequence: first });
            studio.notify(&tf("transcript.shortsMade", &[&count]), false);
        }
        studio.seek(0.0);
        self.follow(studio);
    }

    /// The captions of a short, when they are wanted and the timeline has
    /// none of its own there.
    fn captions_for(&self, short: &Moment, studio: &Studio) -> Option<(Vec<Cue>, CaptionLook)> {
        if !self.short_captions {
            return None;
        }
        let doc = studio.committed();
        let sequence = doc_view::showing(doc)?;
        let captioned = doc.lanes.index().of(sequence).any(|(lane, _)| {
            doc.lanes
                .get(lane)
                .is_some_and(|lane| lane.captions.is_some())
                && doc
                    .items
                    .index()
                    .overlapping(lane, short.from, short.to)
                    .into_iter()
                    .filter_map(|(id, _, _)| doc.items.get(id))
                    .any(|item| doc.is_caption(item))
        });
        if captioned {
            return None;
        }
        // Each clip's words are heard in it, and a caption is of one clip.
        let mut runs: Vec<(ItemId, Vec<Word>)> = Vec::new();
        for (_, word) in self.said().filter(|(_, word)| {
            word.from >= short.from
                && word.to <= short.to
                && !word.text.is_empty()
                && word.filler != Some(Kind::Hesitation)
        }) {
            let said = Word {
                start: doc_view::secs(word.from),
                end: doc_view::secs(word.to),
                text: word.text.clone(),
                confidence: 1.0,
                keyword: false,
            };
            match runs.last_mut() {
                Some((clip, run)) if *clip == word.spot.clip => run.push(said),
                _ => runs.push((word.spot.clip, vec![said])),
            }
        }
        // A sentence picked out of a longer one begins like any other.
        if let Some(first) = runs.first_mut().and_then(|(_, run)| run.first_mut()) {
            first.text = moments::capital(&first.text);
        }
        let frame = FRAMES
            .get(self.short_frame)
            .map(|(width, height)| f64::from(*width) / f64::from(*height));
        crate::panes::captions::cues_for(studio, &runs, frame)
    }

    /// Whether the shared recognizer also needs stopping.
    fn cancel_work(&mut self) -> bool {
        self.then_listen = false;
        !self.cancel.swap(true, Ordering::Relaxed) && self.work == Work::Listening
    }

    /// A new caption run must wait for a previous listener to relinquish both
    /// the in-process gate and the out-of-process cancellation flag.
    pub(super) fn yield_to_captions(
        &mut self,
        transcriber: &concat_speech::transcribe::Transcriber,
    ) -> bool {
        if self.abandon_placement() {
            transcriber.cancel();
        }
        self.work == Work::Listening
    }

    /// Lets go of a project's files, and stops what is being found out
    /// about them. The page and its settings stay.
    pub fn forget(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(asked) = &self.asked {
            asked.cancel.store(true, Ordering::Relaxed);
        }
        *self = TranscriptPane {
            shown: self.shown,
            settings: self.settings,
            kinds: self.kinds,
            short_length: self.short_length,
            short_frame: self.short_frame,
            short_captions: self.short_captions,
            laid: self.laid + 1,
            turned: self.turned,
            open_request: self.open_request,
            ..TranscriptPane::default()
        };
    }

    /// Whether it is to listen as soon as a model is here.
    pub fn waits(&self) -> bool {
        self.then_listen
    }

    /// Brings the page up to the timeline: what is known laid out again,
    /// and a worker sent for what is not.
    pub fn follow(&mut self, studio: &Studio) {
        if self.check_placement(studio.committed(), studio.captions.running) {
            studio.host.transcriber.cancel();
        }
        if !self.shown && !self.active_drop() {
            return;
        }
        self.refresh_sources(studio);
        let doc = studio.committed();
        // Hidden drops need only coverage until publish_placement lays out the final words.
        if self.shown {
            self.lay(studio);
        }
        if self.work == Work::Idle {
            let sources = files(doc);
            let unknown: Vec<_> = sources
                .keys()
                .copied()
                .filter(|source| !self.paths.contains_key(source))
                .filter_map(|source| Some((source, doc.media.get(source.0)?.path.clone())))
                .collect();
            if !unknown.is_empty() {
                self.look(unknown, false, studio);
            } else if self.then_listen
                && fetched(studio).is_none()
                && (model(studio).is_none() || !self.hear(studio))
            {
                self.then_listen = false;
                self.listen(studio, false);
            }
            if self.work == Work::Idle
                && !self.failed.is_empty()
                && let Some(error) = sources.keys().find_map(|src| self.failed.get(src))
            {
                self.message.clone_from(error);
                if self.active_drop() {
                    self.stop_drop();
                    self.open_review();
                }
                return;
            }
            self.finish_placement(studio);
        }
    }

    fn refresh_sources(&mut self, studio: &Studio) {
        let key = model(studio).map(|id| (id, language(studio)));
        if self.work == Work::Idle && self.recognition != key {
            self.recognition = key;
            self.paths.clear();
        }
        self.retain_sources(studio.committed());
    }

    fn retain_sources(&mut self, doc: &Model) {
        self.paths.retain(|source, (path, revision)| {
            doc.media.get(source.0).is_some_and(|media| {
                *path == media.path && *revision == Revision::of(Path::new(path))
            })
        });
        self.facts
            .retain(|source, _| self.paths.contains_key(source));
        self.failed
            .retain(|source, _| self.paths.contains_key(source));
    }

    /// Whether the timeline has sound nobody heard yet, which is where its
    /// pauses are still to be found.
    pub fn to_hear(&self, studio: &Studio) -> bool {
        files(studio.committed())
            .keys()
            .any(|source| self.paths.contains_key(source) && !self.facts.contains_key(source))
    }

    /// Hears the sound on the timeline that nobody heard yet.
    fn hear(&mut self, studio: &Studio) -> bool {
        if self.work != Work::Idle {
            return false;
        }
        let pending = self.pending_reads(studio.committed());
        if pending.is_empty() {
            return false;
        }
        self.look(pending, true, studio);
        true
    }

    fn accept(&mut self, doc: &Model, found: Found) -> bool {
        if !Arc::ptr_eq(&found.job, &self.cancel)
            || self.cancel.load(Ordering::Relaxed)
            || doc
                .media
                .get(found.source.0)
                .is_none_or(|m| m.path != found.path)
            || Revision::of(Path::new(&found.path)) != found.revision
        {
            return false;
        }
        self.remember(found.source, found.path, found.revision, found.what);
        true
    }

    fn remember(&mut self, source: Source, path: String, revision: Option<Revision>, what: Learnt) {
        self.failed.remove(&source);
        self.paths.insert(source, (path, revision));
        self.facts.remove(&source);
        match what {
            Learnt::Known(known) => {
                self.facts.insert(source, known);
            }
            Learnt::Unheard => {}
            Learnt::Failed(error) => {
                self.failed.insert(source, error);
            }
        }
    }

    fn pending_reads(&self, doc: &Model) -> Vec<(Source, String)> {
        files(doc)
            .into_keys()
            .filter(|source| !self.failed.contains_key(source) && !self.facts.contains_key(source))
            .filter_map(|source| Some((source, self.paths.get(&source)?.0.clone())))
            .collect()
    }

    /// Finds out what the store knows of each file, its sound and its
    /// words; with `hear`, a sound it does not know is heard through.
    fn look(&mut self, files: Vec<(Source, String)>, hear: bool, studio: &Studio) {
        self.work = if hear { Work::Looking } else { Work::Recalling };
        self.message.clear();
        self.progress = (0.0, 0.05);
        self.cancel = Arc::default();
        let cancel = Arc::clone(&self.cancel);
        let dirs = studio.host.dirs.clone();
        let language = language(studio);
        let heard_by = hearing(
            &dirs,
            model(studio).as_deref().unwrap_or_default(),
            language.as_deref(),
        )
        .0;
        let epoch = crate::host::project_epoch();
        spawn_long_in_project(
            move || {
                let share = 1.0 / files.len() as f32;
                for (index, (source, path)) in files.into_iter().enumerate() {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(Halt::Cancelled);
                    }
                    let file = Path::new(&path);
                    let revision = Revision::of(file);
                    let mut report = |part: f32| {
                        let done = share * (index as f32 + part);
                        tell(epoch, TranscriptMsg::Progress(done, (done + 0.02).min(1.0)));
                    };
                    let sound = if hear {
                        Sound::of(&dirs, file, source.1, &cancel, &mut report).map(Some)
                    } else {
                        Sound::recall(&dirs, file, source.1, &cancel)
                    };
                    let what = match sound {
                        Ok(Some(mut sound)) => {
                            if heard_by == concat_speech::sensevoice::ID {
                                background::retry_empty(&dirs, file, source.1, &mut sound, &cancel);
                            }
                            let said =
                                Said::known(&dirs, file, source.1, &heard_by, language.as_deref());
                            Learnt::Known(known(
                                sound,
                                said,
                                language.as_deref(),
                                &dirs,
                                (file, source.1),
                                &heard_by,
                                &cancel,
                            ))
                        }
                        Ok(None) => Learnt::Unheard,
                        Err(Halt::Cancelled) => return Err(Halt::Cancelled),
                        Err(Halt::Failed(error)) => {
                            log::warn!("transcript: a file's sound was not read: {error}");
                            Learnt::Failed(error)
                        }
                    };
                    tell(
                        epoch,
                        TranscriptMsg::Found(Box::new(Found {
                            job: Arc::clone(&cancel),
                            source,
                            path,
                            revision,
                            what,
                        })),
                    );
                }
                Ok(())
            },
            |studio, _, _, result| {
                studio.handle(Msg::Transcript(TranscriptMsg::Ended(result)));
            },
        );
    }

    /// Listens for the words of every stretch on the timeline that was not
    /// listened to yet.
    fn listen(&mut self, studio: &Studio, retry_empty: bool) {
        let Some(model_id) = model(studio) else {
            return;
        };
        if self.work != Work::Idle || studio.captions.running {
            return;
        }
        let jobs: Vec<Unheard> = files(studio.committed())
            .into_iter()
            .filter_map(|(source, windows)| {
                let known = self.facts.get(&source)?;
                let left = if retry_empty {
                    Said::default().left_for(&windows, &known.sound, &model_id)
                } else {
                    left(known, &windows, &model_id)
                };
                let (path, revision) = self.paths.get(&source)?.clone();
                (left > 0.0).then(|| Unheard {
                    revision,
                    source,
                    path,
                    sound: Arc::clone(&known.sound),
                    windows,
                    left,
                })
            })
            .collect();
        let whole: f64 = jobs.iter().map(|job| job.left).sum();
        if whole <= 0.0 {
            return;
        }
        self.work = Work::Listening;
        self.message.clear();
        // Loading the model is the first of it, and says nothing.
        self.progress = (0.0, 0.1);
        self.cancel = Arc::default();
        let cancel = Arc::clone(&self.cancel);
        let dirs = studio.host.dirs.clone();
        let transcriber = Arc::clone(&studio.host.transcriber);
        let language = language(studio);
        let (heard_by, exact) = hearing(&dirs, &model_id, language.as_deref());
        let epoch = crate::host::project_epoch();
        log::info!("transcript: listening to {whole:.0} s of sound");
        spawn_long_in_project(
            move || {
                let mut before = 0.0;
                for job in jobs {
                    let Unheard {
                        revision,
                        source,
                        path,
                        sound,
                        windows,
                        left,
                    } = job;
                    if cancel.load(Ordering::Relaxed) {
                        return Err(Halt::Cancelled);
                    }
                    if Revision::of(Path::new(&path)) != revision {
                        return Err("source changed during transcription".into());
                    }
                    let mut within = 0.0;
                    let mut listen = |from: f64, long: f64| {
                        let request = TranscribeRequest {
                            path: path.clone(),
                            audio_stream: source.1,
                            source_start: from,
                            window: long,
                            model_id: model_id.clone(),
                            language: (!concat_speech::transcribe::english_only(&model_id))
                                .then(|| language.clone())
                                .flatten(),
                            speech: Some(
                                sound
                                    .speech
                                    .iter()
                                    .map(|s| (s.0.max(from) - from, s.1.min(from + long) - from))
                                    .filter(|(start, end)| start < end)
                                    .collect(),
                            ),
                        };
                        let (low, share) = ((before + within) / whole, long / whole);
                        let report = move |stage: JobStage| {
                            if let JobStage::Working { done, next } = stage {
                                let at = |part: f32| {
                                    (low + share * f64::from(part)).clamp(0.0, 1.0) as f32
                                };
                                tell(epoch, TranscriptMsg::Progress(at(done), at(next)));
                            }
                        };
                        let heard = apart(&dirs, &request, report)
                            .unwrap_or_else(|| transcriber.transcribe(&dirs, &request, report));
                        within += long;
                        heard
                    };
                    let mut listener = Listener {
                        model: &heard_by,
                        language: language.as_deref(),
                        exact,
                        listen: &mut listen,
                    };
                    let said = Said::listen(
                        (&dirs, Path::new(&path), source.1),
                        &sound,
                        &windows,
                        &mut listener,
                        &cancel,
                        retry_empty,
                    )?;
                    let known = known(
                        (*sound).clone(),
                        Some(said),
                        language.as_deref(),
                        &dirs,
                        (Path::new(&path), source.1),
                        &heard_by,
                        &cancel,
                    );
                    tell(
                        epoch,
                        TranscriptMsg::Found(Box::new(Found {
                            job: Arc::clone(&cancel),
                            source,
                            path: path.clone(),
                            revision,
                            what: Learnt::Known(known),
                        })),
                    );
                    before += left;
                }
                Ok(())
            },
            |studio, _, _, result| {
                studio.handle(Msg::Transcript(TranscriptMsg::Ended(result)));
                if studio.captions.running {
                    studio.handle(Msg::Captions(
                        super::captions::CaptionsMsg::ListenerReleased,
                    ));
                }
            },
        );
    }

    /// Lays the text out from what is known, and works out what each
    /// button would cut.
    fn lay(&mut self, studio: &Studio) {
        let step = studio
            .session
            .as_ref()
            .and_then(|s| s.undo_revisions().next());
        self.lay_document(studio.committed(), language(studio).as_deref(), step);
    }

    fn lay_document(
        &mut self,
        doc: &Model,
        spoken: Option<&str>,
        step: Option<concat_doc::Revision>,
    ) {
        let Some(sequence) = doc_view::showing(doc) else {
            return;
        };
        if self.removed.show(step, sequence) {
            self.laid += 1;
        }
        let switched = self.of.replace(sequence) != Some(sequence);
        if switched {
            self.turned += 1;
            self.review = review::Review::default();
            self.before_cut = None;
            self.query.clear();
            self.finds.clear();
        }
        self.hints = if self.match_script {
            sentences::hints(doc, sequence)
        } else {
            Vec::new()
        };
        let sensevoice = self
            .recognition
            .as_ref()
            .is_some_and(|(id, _)| id == concat_speech::sensevoice::ID);
        self.aligned =
            alignment::aligned(doc, sequence, &self.facts, &self.hints, spoken, sensevoice);
        let (lines, pauses, review_pauses, mut rows) = review_rows(
            doc,
            sequence,
            &self.aligned,
            &self.settings,
            &self.hints,
            sensevoice,
            spoken,
        );
        self.review_repeats = invalid::review_repeats(doc, &self.aligned, &lines);
        self.lines = lines;
        if self.match_script {
            manuscript::restore(doc, sequence, &mut rows);
        }
        let caption_ends = timing::caption_ends(
            doc,
            sequence,
            &rows,
            &self.aligned,
            sensevoice && self.hints.is_empty(),
        );
        if self.caption_ends != caption_ends {
            self.caption_ends = caption_ends;
            // Undo can change a cue end without changing any ASR word.
            self.laid += 1;
        }
        self.pauses = Some(pauses);
        self.review_pauses = Some(review_pauses);
        let lengths = LENGTHS[self.short_length];
        // One that is short already is not offered as a short of itself.
        self.shorts = if doc_view::secs(doc_view::duration(doc)) <= lengths.most {
            Vec::new()
        } else {
            moments::find(doc, &self.lines, &self.aligned, lengths, spoken)
        };
        self.shorts.truncate(OFFERED);
        if switched || (!self.review.keep(&rows) && rows != self.rows) {
            let first_text = switched
                || !self
                    .rows
                    .iter()
                    .any(|r| matches!(r.pieces.first(), Some(Piece::Said(_))))
                    && rows
                        .iter()
                        .any(|r| matches!(r.pieces.first(), Some(Piece::Said(_))));
            // Undoing a caption edit can renumber every following row.
            // Carry only checked rows with identical audio in this timeline.
            self.checked = if switched {
                BTreeSet::new()
            } else {
                self.retained_suggestions(&rows)
            };
            self.rows = rows;
            self.laid += 1;
            self.selected = None;
            if self
                .before_cut
                .as_ref()
                .is_some_and(|cut| cut.original == self.rows)
            {
                if let Some(cut) = self.before_cut.take() {
                    self.checked = cut.checked;
                }
            } else if first_text {
                self.checked = self.invalid_indices();
            }
            self.saving = if self.checked.is_empty() {
                0.0
            } else {
                seconds(self.strike(doc).saved())
            };
            self.finds = self.matches();
            self.find = self.find.min(self.finds.len().saturating_sub(1));
        }
        self.refresh_fillers(doc);
    }

    /// Makes a cut, and says how much shorter it left the video. Whether
    /// there was anything to cut.
    fn make(&mut self, plan: Option<Plan>, studio: &mut Studio) -> bool {
        let saved = plan.as_ref().map_or(0.0, |plan| seconds(plan.saved()));
        let Some(command) = plan.and_then(Plan::command) else {
            studio.notify(&t("transcript.nothingToCut"), true);
            return false;
        };
        let review = if let Command::CutOut { spans, .. } = &command {
            log::info!(
                "transcript: {} stretches cut, {saved:.2} s in all",
                spans.len()
            );
            self.capture_cut(spans)
        } else {
            None
        };
        let _told = crate::studio::Asked::told();
        studio.flush_commit();
        let Some(before) = studio.session.as_ref().map(|session| session.document()) else {
            return false;
        };
        let command = if review.is_some() {
            self.cut_command(studio.committed(), command)
        } else {
            command
        };
        studio.apply(command);
        if studio
            .session
            .as_ref()
            .is_none_or(|session| Document::ptr_eq(&before, &session.document()))
        {
            return false;
        }
        self.before_cut = review;
        if let (Some(cut), Some(session), Some(sequence)) =
            (&mut self.before_cut, &studio.session, self.of)
        {
            self.removed.record(session.undo_revisions(), sequence, cut);
        }
        self.selected = None;
        self.checked.clear();
        // The pieces left are the whole video: selected, the next Delete
        // would take all of it.
        studio.selection.clear();
        studio.notify(&tf("transcript.shorter", &[&format!("{saved:.1}")]), false);
        self.follow(studio);
        true
    }

    /// What taking the selection out cuts: its words with the quiet
    /// around them, and the pauses selected with them.
    fn strike(&self, doc: &Model) -> Plan {
        strike_rows(
            doc,
            &self.aligned,
            &self.rows,
            |place| self.chosen(place),
            self.pauses
                .as_ref()
                .map(|auto| (auto, self.review_pauses.as_ref())),
        )
    }

    fn chosen(&self, place: Place) -> bool {
        self.checked.contains(&place.0)
            || self
                .selected_range()
                .is_some_and(|(a, b)| a <= place && place <= b)
    }

    /// The selection's first piece and its last.
    pub fn selected_range(&self) -> Option<(Place, Place)> {
        self.selected.map(|(a, b)| (a.min(b), a.max(b)))
    }

    fn toggle_row(&mut self, index: usize) {
        if let Some((from, to)) = self.selected_range() {
            self.checked.extend(
                (from.0..=to.0)
                    .filter(|&i| (i, 0) >= from && (i, self.rows[i].pieces.len() - 1) <= to),
            );
            self.selected = None;
        }
        if !self.checked.remove(&index) {
            self.checked.insert(index);
        }
    }

    /// Masked pauses and uncertain restarts require an individual choice.
    pub(crate) fn needs_listening(&self, row: &Row) -> bool {
        match row.pieces.as_slice() {
            [Piece::Pause(span)] => self
                .pauses
                .as_ref()
                .is_some_and(|p| p.spans.binary_search(span).is_err()),
            pieces => pieces.iter().any(|p| {
                matches!(p, Piece::Said(w)
                if w.filler.is_some() && self.review_repeats.contains(&w.spot))
            }),
        }
    }

    fn invalid_indices(&self) -> BTreeSet<usize> {
        self.rows
            .iter()
            .enumerate()
            .filter_map(|(i, row)| self.suggestion_kind(row).map(|_| i))
            .collect()
    }

    pub fn invalid_count(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| self.suggestion_kind(r).is_some())
            .count()
    }

    pub fn selected_invalid_count(&self) -> usize {
        let range = self.selected_range();
        self.rows
            .iter()
            .enumerate()
            .filter(|&(i, r)| {
                self.suggestion_kind(r).is_some()
                    && (self.checked.contains(&i)
                        || range.is_some_and(|(a, b)| a <= (i, 0) && b >= (i, r.pieces.len() - 1)))
            })
            .count()
    }

    fn piece(&self, (line, word): Place) -> Option<&Piece> {
        self.rows.get(line)?.pieces.get(word)
    }

    /// Search navigation must not arm the Delete key for a word or clip.
    /// Seek inside the first visible frame. A fractional ASR timestamp
    /// rounded down to a video frame can otherwise show the previous cue.
    fn show_caption(&self, studio: &mut Studio, row: &Row, mut at: Tick, glyph: Option<usize>) {
        let spoken = matches!(row.pieces.first(), Some(Piece::Said(_)));
        if spoken {
            studio.flush_commit();
            let doc = studio.committed();
            let caption = self.of.and_then(|seq| {
                doc.lanes
                    .index()
                    .of(seq)
                    .filter(|(lane, _)| {
                        manuscript::review_lane(doc, *lane)
                            && doc.lanes.get(*lane).is_some_and(|l| l.visible)
                    })
                    .find_map(|(lane, _)| {
                        doc.items
                            .index()
                            .on_lane(lane)
                            .find(|(_, start, _)| *start == row.at)
                            .map(|(id, _, _)| id)
                    })
            });
            if let Some(id) = caption {
                // Seek the marked glyph using the committed cue, including
                // manual splits, instead of jumping back to the first word.
                if let Some(index) = glyph
                    && let Some((start, _)) = row.glyphs().get(index)
                    && let Some(title) = doc.items.get(id).and_then(|item| doc_view::title(item))
                    && let Some(word) = title.words.iter().find(|w| w.from as usize == *start)
                {
                    at = row.at + (doc_view::tick(word.start) - Tick::ZERO);
                }
                studio.selection = vec![id.to_string()];
            }
        }
        let time = doc_view::secs(if spoken {
            at.max(row.at)
        } else {
            self.display_start(row)
        });
        let fps = f64::from(studio.frame_rate().max(1.0));
        let target = if spoken {
            ((time * fps - 1e-6).ceil() + 0.01) / fps
        } else {
            time
        };
        studio.seek(target as f32);
    }

    fn go_to_find(&mut self, studio: &mut Studio) {
        let hit = self.finds.get(self.find).copied();

        if let Some((from, _)) = hit
            && let Some(piece) = self.piece(from)
        {
            self.show_caption(studio, &self.rows[from.0], piece.from(), None);
        }
    }

    /// Where the words looked for are: the one it is on, from one, of how
    /// many. None when nothing is looked for.
    pub fn find_of(&self) -> Option<(usize, usize)> {
        (!self.query.trim().is_empty()).then(|| {
            let count = self.finds.len();
            ((self.find + 1).min(count), count)
        })
    }

    /// The word being said at `playhead`.
    pub fn playing(&self, playhead: f32) -> Option<Place> {
        if !self.shown {
            return None;
        }
        let at = doc_view::tick(f64::from(playhead));
        // Compare in the playhead's own precision so that clicking a pause
        // at e.g. 2.10 s cannot round just below the boundary and stay behind.
        let line = self
            .rows
            .partition_point(|row| doc_view::secs(self.display_start(row)) as f32 <= playhead)
            .checked_sub(1)?;
        let pieces = &self.rows[line].pieces;
        if let [Piece::Pause((from, to))] = pieces.as_slice() {
            return (at < self.pause_span(*from, *to).1).then_some((line, 0));
        }
        let word = pieces
            .partition_point(|piece| doc_view::secs(piece.from()) as f32 <= playhead)
            .saturating_sub(1);
        let linger = TickDur::from_millis(400)?;
        (at < pieces[word].to() + linger).then_some((line, word))
    }

    /// The shortest pause taken out, in seconds.
    pub fn shortest(&self) -> f64 {
        self.settings.shortest
    }

    /// A pause label, playback highlight and click all use the same visible
    /// interval. Keep the safer, padded cut bounds in Piece::Pause untouched.
    pub(crate) fn display_start(&self, row: &Row) -> Tick {
        match row.pieces.as_slice() {
            [Piece::Pause((from, to))] => self.pause_span(*from, *to).0,
            _ => row.at,
        }
    }

    pub fn pause_length(&self, from: Tick, to: Tick) -> f64 {
        let (start, end) = self.pause_span(from, to);
        seconds(end - start)
    }

    fn pause_span(&self, from: Tick, to: Tick) -> (Tick, Tick) {
        if alignment::gap(&self.hints, (from, to)).is_some() {
            let i = self.hints.partition_point(|hint| hint.start <= from);
            let left = i.checked_sub(1).map_or(Tick::ZERO, |n| self.hints[n].end);
            return (left, self.hints[i].start);
        }
        // Describe the heard pause, not just the part left after padding.
        let i = self.rows.partition_point(|row| row.at < from);
        let previous = i.checked_sub(1).and_then(|n| self.rows.get(n));
        let next = self.rows.get(i + 1);
        // Show the same gap the reader sees on the caption track. Never
        // feed presentation padding back to the acoustic cut planner.
        if !self.caption_ends.is_empty()
            && let Some(right) = next.filter(|r| matches!(r.pieces.first(), Some(Piece::Said(_))))
            && let Some(left) =
                previous.map_or(Some(Tick::ZERO), |r| self.caption_ends.get(&r.at).copied())
            && left < right.at
            && left <= to
            && right.at >= to
            && seconds(right.at - to) <= 0.6
            && (doc_view::secs(left) - doc_view::secs(from)).abs() <= 0.45
        {
            return (left, right.at);
        }
        let before = previous.and_then(|row| row.pieces.last());
        let after = next.and_then(|r| r.pieces.first());
        let start = before.map(Piece::to).unwrap_or(Tick::ZERO);
        if let Some(Piece::Said(right)) = after
            && start <= from
            && to <= right.from
            && seconds(from - start) <= 0.45
            && seconds(right.from - to) <= 0.6
        {
            return (start, right.from);
        }
        (from, to)
    }

    /// How many pauses there are, and the seconds they take.
    pub fn pauses(&self) -> (usize, f64) {
        told(self.pauses.as_ref())
    }

    /// How many stretches the fillers ticked are, and their seconds.
    pub fn fillers(&self) -> (usize, f64) {
        told(self.fillers.as_ref())
    }

    /// How far the looking for people in the shorts asked for is, while it
    /// runs.
    pub fn framing(&self) -> Option<f32> {
        self.asked.as_ref().map(|asked| asked.progress)
    }

    /// What the page offers now.
    pub fn stage(&self, studio: &Studio) -> Stage {
        let files = files(studio.committed());
        if files.is_empty() {
            return Stage::Silent;
        }
        match self.work {
            Work::Looking => return Stage::Looking,
            Work::Listening => return Stage::Listening,
            Work::Idle | Work::Recalling => {}
        }
        let selected = model(studio);
        let everything = selected.as_ref().is_some_and(|model| {
            files.iter().all(|(source, windows)| {
                self.facts
                    .get(source)
                    .is_some_and(|known| left(known, windows, model) <= 0.0)
            })
        });
        if everything {
            Stage::Heard
        } else if fetched(studio).is_some() {
            Stage::Fetching
        } else if selected.is_none() {
            Stage::NoModel
        } else {
            Stage::Ready
        }
    }
}

/// A plan as the page tells it.
fn told(plan: Option<&Plan>) -> (usize, f64) {
    plan.map_or((0, 0.0), |plan| (plan.spans.len(), seconds(plan.saved())))
}

/// The document with `commands` made on it, and the timelines they made: a
/// look ahead, with the names the edit itself will give them.
fn shorts_of(
    document: &Document<Model>,
    commands: &[Command],
) -> Option<(Document<Model>, Vec<SequenceId>)> {
    let before = document.tables().view.tabs.len();
    let commands = commands.to_vec();
    let (after, _) = made(document, &Command::Batch { commands })
        .inspect_err(|error| log::warn!("transcript: no shorts can be made: {error:?}"))
        .ok()?;
    let shorts = after.tables().view.tabs.get(before..)?.to_vec();
    Some((after, shorts))
}

/// The stretch of a file a clip shows, as [`Pictured`] names it.
fn seen(clip: &reframe::Overflow) -> Seen {
    let ms = |at: f64| (at * 1000.0).round() as i64;
    (clip.path.clone(), ms(clip.window.0), ms(clip.window.1))
}

/// Looks for the people in each stretch. A file that cannot be looked at
/// is left out: its clips stay framed from the middle.
fn pictured(
    dirs: &concat_host::dirs::AppDirs,
    wanted: BTreeSet<Seen>,
    cancel: &AtomicBool,
    epoch: u64,
) -> Result<Pictured, Halt> {
    let threads = std::thread::available_parallelism().map_or(4, |count| count.get());
    let whole: i64 = wanted.iter().map(|(_, from, to)| to - from).sum();
    let mut before = 0;
    let mut found = Pictured::new();
    for stretch in wanted {
        let (path, from, to) = &stretch;
        let long = to - from;
        let mut told = 0.0;
        let mut progress = |done: f32| {
            let share = (before as f32 + done * long as f32) / whole.max(1) as f32;
            if share - told >= 0.01 {
                told = share;
                tell(epoch, TranscriptMsg::Framing(share));
            }
        };
        let window = (*from as f64 / 1000.0, *to as f64 / 1000.0);
        match People::within(
            dirs,
            Path::new(path),
            window,
            threads,
            cancel,
            &mut progress,
        ) {
            Ok(seen) => {
                found.insert(stretch.clone(), seen);
            }
            Err(Halt::Cancelled) => return Err(Halt::Cancelled),
            Err(Halt::Failed(error)) => {
                log::warn!("transcript: nobody was looked for in a file: {error}");
            }
        }
        before += long;
    }
    Ok(found)
}

/// Hands a worker's message to the page, while its project is open.
fn tell(epoch: u64, msg: TranscriptMsg) {
    let publish = match msg {
        TranscriptMsg::Progress(..) => Studio::publish_transcript_progress,
        TranscriptMsg::Found(_) => Studio::publish_transcript,
        _ => Studio::publish,
    };
    deliver_then(
        Some(epoch),
        msg,
        |studio, _, _, msg| studio.handle(Msg::Transcript(msg)),
        publish,
    );
}

/// Hears in a process of its own where the machine can start one, as the
/// captions do: a recogniser failing there never takes the editor along.
fn apart(
    dirs: &concat_host::dirs::AppDirs,
    request: &TranscribeRequest,
    report: impl FnMut(JobStage),
) -> Option<Result<Vec<concat_speech::transcribe::Segment>, Halt>> {
    if std::env::var_os("CONCAT_TRANSCRIBE_IN_PROCESS").is_some() {
        return None;
    }
    let program = std::env::current_exe().ok()?;
    concat_speech::apart::transcribe(&program, dirs, request, report)
}

fn voiced(sound: &Sound, word: &Word) -> bool {
    let i = sound.speech.partition_point(|s| s.1 <= word.start);
    sound.speech.get(i).is_some_and(|s| s.0 < word.end)
}

// Apply the same guard on initial recognition and after timing corrections.
fn review_fillers(
    said: &Said,
    sound: &Sound,
    language: Option<&str>,
    sensevoice: bool,
) -> Vec<fillers::Filler> {
    let mut found = fillers::find(said, sound, language);
    if sensevoice {
        found.retain(|f| said.words[f.words.clone()].iter().all(|w| voiced(sound, w)));
    }
    found
}

/// Everything known of a file, from its sound and its words.
fn known(
    sound: Sound,
    said: Option<Said>,
    language: Option<&str>,
    dirs: &concat_host::AppDirs,
    (file, stream): (&Path, Option<u32>),
    model: &str,
    cancel: &AtomicBool,
) -> Known {
    let background_gaps = said
        .as_ref()
        .filter(|_| model == concat_speech::sensevoice::ID)
        .map(|said| background::find(dirs, file, stream, &sound, said, cancel))
        .unwrap_or_default();
    let fillers = said
        .as_ref()
        .map(|said| {
            review_fillers(
                said,
                &sound,
                language,
                model == concat_speech::sensevoice::ID,
            )
        })
        .unwrap_or_default();
    let sound = Arc::new(sound);
    Known {
        quiet: Arc::new(concat_footage::pauses::Quiet::of(&sound)),
        sound,
        said: said.map(Arc::new),
        fillers: fillers.into(),
        background_gaps: background_gaps.into(),
    }
}

/// The files heard on the timeline, each with the stretches of it that
/// are.
fn files(doc: &Model) -> BTreeMap<Source, Vec<(f64, f64)>> {
    let mut out: BTreeMap<Source, Vec<(f64, f64)>> = BTreeMap::new();
    let Some(sequence) = doc_view::showing(doc) else {
        return out;
    };
    for (clip, source) in transcript::clips(doc, sequence) {
        if let Some(window) = doc.items.get(clip).and_then(|item| window(item)) {
            out.entry(source).or_default().push(window);
        }
    }
    out
}

/// The seconds of `windows` nobody listened to yet.
fn left(known: &Known, windows: &[(f64, f64)], model: &str) -> f64 {
    match &known.said {
        Some(said) => said.left_for(windows, &known.sound, model),
        None => Said::default().left_for(windows, &known.sound, model),
    }
}

/// The transcriber chosen, as the Captions page chooses it.
fn model(studio: &Studio) -> Option<String> {
    installed(&studio.settings.transcribers)
        .get(super::settings::speech_index(
            studio,
            language(studio).as_deref(),
        )?)
        .map(|model| model.id.clone())
}

/// The language the person said is spoken; `None` to tell by ear.
fn language(studio: &Studio) -> Option<String> {
    studio
        .prefs
        .caption_language
        .clone()
        .filter(|code| !code.is_empty())
}

/// What to fetch for somebody with nothing installed: what times words
/// best in their language.
pub fn best_model(studio: &Studio) -> &'static str {
    if super::settings::chinese_speech(language(studio).as_deref()) {
        return concat_speech::sensevoice::ID;
    }
    let covered = language(studio).is_none_or(|code| concat_speech::parakeet::covers(&code));
    if covered {
        concat_speech::parakeet::ID
    } else {
        "small"
    }
}

/// How much of a model being fetched is here, 0 to 1.
pub fn fetched(studio: &Studio) -> Option<f32> {
    studio
        .settings
        .transcribers
        .iter()
        .find_map(|model| Some(model.fetched? / model.megabytes.max(1.0)))
        .map(|part| part.clamp(0.0, 1.0))
}

/// A pause belongs only to the clips that approved it. A piece sharing a
/// source word with another row keeps its exact bounds and its clip, even
/// when rows from other lanes interleave the two halves.
fn strike_rows(
    doc: &Model,
    facts: &Facts,
    rows: &[Row],
    chosen: impl Fn(Place) -> bool,
    pauses: Option<(&Plan, Option<&Plan>)>,
) -> Plan {
    let mut seen = BTreeSet::new();
    let mut divided = BTreeSet::new();
    for piece in rows.iter().flat_map(|r| &r.pieces) {
        if let Piece::Said(w) = piece
            && !seen.insert(w.spot)
        {
            divided.insert(w.spot);
        }
    }

    let mut words = Vec::new();
    let mut placed = Vec::new();
    let mut protected = Vec::new();
    let mut quiet = BTreeSet::new();
    for (i, row) in rows.iter().enumerate() {
        for (j, piece) in row.pieces.iter().enumerate() {
            match piece {
                Piece::Pause(span) if chosen((i, j)) => {
                    quiet.insert(*span);
                }
                Piece::Pause(span) => protected.push(*span),
                Piece::Said(w) if chosen((i, j)) => {
                    if divided.contains(&w.spot) {
                        placed.push((w.spot.clip, (w.from, w.to)));
                    } else {
                        words.push(w.spot);
                    }
                }
                Piece::Said(w) if divided.contains(&w.spot) => protected.push((w.from, w.to)),
                Piece::Said(_) => {}
            }
        }
    }
    if let Some((auto, review)) = pauses
        && !quiet.is_empty()
    {
        // Only materialize overlapping pairs, even on long, heavily cut timelines.
        for plan in std::iter::once(auto).chain(review) {
            let selected: Vec<_> = plan
                .spans
                .iter()
                .copied()
                .filter(|span| quiet.remove(span))
                .collect();
            for &clip in &plan.clips {
                let Some(item) = doc.items.get(clip) else {
                    continue;
                };
                let first = selected.partition_point(|&(_, b)| b <= item.start);
                for &span in selected[first..]
                    .iter()
                    .take_while(|&&(a, _)| a < item.start + item.len)
                {
                    placed.push((clip, span));
                }
            }
        }
    }
    // A stale selection has no current permission to remove a pause.
    protected.extend(quiet);
    timing::protect_adjacent_pauses(doc, facts, rows, chosen, &mut protected);
    // Native heard links follow their own source. Coincident subtitle tracks
    // have no such guarantee and retain the planner's overlay protection.
    transcript::strike_selection(doc, facts, &words, &placed, &protected)
}

fn review_rows(
    doc: &Model,
    sequence: SequenceId,
    facts: &Facts,
    settings: &Pauses,
    hints: &[sentences::Hint],
    sensevoice: bool,
    language: Option<&str>,
) -> (Vec<Line>, Plan, Plan, Vec<Row>) {
    let mut lines = transcript::lines(doc, sequence, facts);
    invalid::visible_repeats(&mut lines);
    let (pauses, review) = talking_pauses(doc, sequence, facts, settings, hints, sensevoice);
    let mut visible = pauses.spans.clone();
    visible.extend_from_slice(&review.spans);
    visible.sort_unstable();
    let mut rows = sentences::lay(&lines, &visible, hints, language);
    if matches!(language, Some("zh" | "yue")) {
        alignment::proofread(doc, facts, &mut rows, hints);
    }
    invalid::isolate(&mut rows);
    invalid::keep_last_attempt(&mut rows);
    if sensevoice && hints.is_empty() {
        timing::caption_starts(doc, sequence, facts, &mut rows);
        alignment::caption_times(&mut rows);
    }
    (lines, pauses, review, rows)
}

/// A missed VAD hit is not enough to rule out speech on a parallel track.
/// Keep the native planner's frame snapping, overlap guards and breath padding.
fn talking_pauses(
    doc: &Model,
    sequence: SequenceId,
    facts: &Facts,
    settings: &Pauses,
    hints: &[sentences::Hint],
    sensevoice: bool,
) -> (Plan, Plan) {
    use concat_doc::model::{MediaKind, Take};
    use concat_footage::edits::{Cuts, plan};
    let mut manual = Vec::new();
    let mut cuts = Vec::new();
    for (lane, _) in doc.lanes.index().of(sequence) {
        for (clip, _, _) in doc.items.index().on_lane(lane) {
            let Some(item) = doc.items.get(clip) else {
                continue;
            };
            let Some(cut) = concat_footage::edits::cut_of(item) else {
                continue;
            };
            let media = doc
                .media
                .get(cut.media)
                .filter(|m| !m.placeholder && !matches!(m.kind, MediaKind::Unknown(_)))
                .filter(|_| matches!(cut.take, Take::Whole | Take::Sound));
            if media
                .is_some_and(|m| !m.has_sound && m.kind != MediaKind::Audio && m.streams.is_empty())
            {
                continue;
            }
            // Missing, failed and unsupported sources veto both kinds of pause.
            let analysis = media.and_then(|_| facts.get(&(cut.media, cut.stream)));
            let veto = || Cuts {
                clip,
                source: Vec::new(),
            };
            let Some((known, (from, to))) = analysis.zip(window(item)) else {
                cuts.push(veto());
                manual.push(veto());
                continue;
            };
            let sound = &known.sound;
            if !sound.speech.iter().any(|&(a, b)| a < to && b > from) {
                // Only a fully heard window without words can yield to the
                // speaker. This is per clip, including reuse after a trim.
                if !known.said.as_ref().is_some_and(|said| {
                    said.heard.iter().any(|&(a, b)| a <= from && b >= to)
                        && !said.words.iter().any(|w| w.start < to && w.end > from)
                }) {
                    cuts.push(veto());
                    manual.push(veto());
                }
                continue;
            }
            let mut review = Vec::new();
            let quiet = known.quiet();
            let mut source = settings.in_window(&quiet, from, to);
            // Near a threshold require a second signal. CTC blanks alone can
            // also occur inside speech. Always retain the acoustic safety pads.
            let adjacent = |a: f64, b: f64| {
                let words = &known.said.as_ref()?.words;
                let i = words.partition_point(|w| w.end <= a);
                let left = words.get(i.checked_sub(1)?)?;
                let right = words.get(i)?;
                // Adjacent words can lie across an edit in the same source file.
                // Only the acoustic cut itself must stay inside the clip.
                (right.start >= b).then_some((left, right))
            };
            if sensevoice || !hints.is_empty() {
                let relaxed = Pauses {
                    shortest: (settings.shortest - 0.08).max(0.2),
                    ..*settings
                };
                let original = &source;
                let extra: Vec<_> = relaxed
                    .in_window(&quiet, from, to)
                    .into_iter()
                    .filter(|&(a, b)| {
                        if original.binary_search_by(|p| p.0.total_cmp(&a)).is_ok() {
                            return false;
                        }
                        if sensevoice
                            && adjacent(a, b).is_some_and(|(l, r)| {
                                concat_speech::words::chinese::hesitation(&l.text)
                                    && r.start - l.end >= settings.shortest + 0.1
                            })
                        {
                            return true;
                        }
                        let Some(span) =
                            concat_doc::commands::plays(item, doc_view::tick(a), doc_view::tick(b))
                        else {
                            return false;
                        };
                        alignment::gap(hints, span).is_some_and(|gap| gap >= settings.shortest)
                    })
                    .collect();
                source.extend(extra);
            }
            if sensevoice
                && hints.is_empty()
                && let Some(said) = &known.said
            {
                timing::pauses(sound, quiet.level, said, settings, (from, to), &mut source);
            }
            // The detector can miss a whole phrase under music. Never
            // include a recognized word in a suggested silence cut.
            if let Some(said) = &known.said {
                source.retain(|&(a, b)| {
                    let i = said.words.partition_point(|w| w.end <= a);
                    if said.words.get(i).is_some_and(|w| w.start < b) {
                        return false;
                    }
                    if sensevoice
                        && b - a < settings.shortest
                        && let Some((l, r)) = adjacent(a, b)
                    {
                        return r.start - l.end >= settings.shortest + 0.1;
                    }
                    true
                });
                if sensevoice && hints.is_empty() {
                    timing::trim_padding(
                        sound,
                        quiet.level,
                        said,
                        settings,
                        (from, to),
                        &mut source,
                    );
                    timing::sentence_breaths(
                        sound,
                        quiet.level,
                        said,
                        settings,
                        (from, to),
                        &mut source,
                    );
                }
                if sensevoice {
                    review = background::add(
                        &known.background_gaps,
                        said,
                        settings,
                        (from, to),
                        &mut source,
                    );
                }
            }
            // Include every clip, even those without a candidate, so speech
            // on a parallel track vetoes a review cut exactly as in auto mode.
            manual.push(Cuts {
                clip,
                source: review,
            });
            cuts.push(Cuts { clip, source });
        }
    }
    (plan(doc, &cuts), plan(doc, &manual))
}

/// The letters and digits of a text, small: what a search goes by.
fn plain(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn search_key(text: &str) -> String {
    plain(&sentences::simplify_chinese(text))
}

/// Where `query` is said: its words one after another, the last of them as
/// far as it is typed.
fn found(rows: &[Row], query: &str) -> Vec<(Place, Place)> {
    if query.chars().any(|c| ('一'..='鿿').contains(&c)) {
        let needle = search_key(query);
        if needle.is_empty() {
            return Vec::new();
        }
        let mut text = String::new();
        let mut places = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            for (j, piece) in row.pieces.iter().enumerate() {
                if let Piece::Said(word) = piece {
                    let token = search_key(&word.text);
                    places.extend(std::iter::repeat_n((i, j), token.len()));
                    text.push_str(&token);
                }
            }
        }
        return text
            .match_indices(&needle)
            .map(|(i, _)| (places[i], places[i + needle.len() - 1]))
            .collect();
    }
    let wanted: Vec<String> = query
        .split_whitespace()
        .map(plain)
        .filter(|word| !word.is_empty())
        .collect();
    let Some((last, first)) = wanted.split_last() else {
        return Vec::new();
    };
    let said: Vec<(Place, String)> = rows
        .iter()
        .enumerate()
        .flat_map(|(line, row)| {
            row.pieces
                .iter()
                .enumerate()
                .filter_map(move |(word, piece)| match piece {
                    Piece::Said(said) if !said.text.is_empty() => {
                        Some(((line, word), plain(&said.text)))
                    }
                    _ => None,
                })
        })
        .collect();
    said.windows(wanted.len())
        .filter(|run| {
            run.iter().zip(first).all(|((_, word), want)| word == want)
                && run.last().is_some_and(|(_, word)| word.starts_with(last))
        })
        .filter_map(|run| Some((run.first()?.0, run.last()?.0)))
        .collect()
}

#[cfg(test)]
mod field_tests;
#[cfg(test)]
mod tests {
    use super::*;
    use concat_doc::TypedId;
    use concat_footage::transcript::{Spot, What};
    use field_tests::{cached_facts, populate};

    pub(super) fn word(index: usize, from: f64, text: &str) -> Placed {
        let at = |s: f64| Tick::from_display_seconds(s).unwrap();
        Placed {
            spot: Spot {
                clip: ItemId::from_raw(concat_doc::RawId::from_bits(1).unwrap()),
                what: What::Word(index),
            },
            text: text.into(),
            from: at(from),
            to: at(from + 0.4),
            filler: None,
        }
    }

    fn selected_pieces(pane: &TranscriptPane) -> usize {
        pane.rows
            .iter()
            .enumerate()
            .map(|(i, row)| {
                (0..row.pieces.len())
                    .filter(|&j| pane.chosen((i, j)))
                    .count()
            })
            .sum()
    }

    pub(super) fn rows() -> Vec<Row> {
        let lines = [
            Line {
                words: vec![word(0, 1.0, "So,"), word(1, 1.5, "we")],
            },
            Line {
                words: vec![
                    word(2, 5.0, "We"),
                    word(3, 5.5, "can't"),
                    word(4, 6.0, "go."),
                ],
            },
        ];
        let at = |s: f64| Tick::from_display_seconds(s).unwrap();
        sentences::lay(&lines, &[(at(0.0), at(0.9)), (at(2.0), at(4.9))], &[], None)
    }

    #[test]
    fn repeated_attempts_leave_one_take_and_do_not_change_pauses() {
        let attempt = |i: usize| {
            let mut w = word(i, i as f64, "重来");
            w.filler = Some(Kind::Repeat);
            Row {
                at: w.from,
                pieces: vec![Piece::Said(w)],
                marks: Default::default(),
            }
        };
        let mut rows = vec![attempt(1), rows()[2].clone(), attempt(2), attempt(3)];
        invalid::keep_last_attempt(&mut rows);
        assert!(rows[0].invalid() && rows[1].invalid() && rows[2].invalid());
        assert!(!rows[3].invalid());
    }

    #[test]
    fn a_masked_gap_is_seekable_but_never_in_automatic_selection() {
        let mut pane = TranscriptPane {
            rows: rows(),
            ..Default::default()
        };
        let Piece::Pause(trusted) = pane.rows[0].pieces[0] else {
            panic!()
        };
        pane.pauses = Some(Plan {
            clips: vec![],
            spans: vec![trusted],
        });
        assert!(pane.needs_listening(&pane.rows[2]));
        assert!(!pane.needs_listening(&pane.rows[0]));
        assert_eq!(pane.invalid_indices(), BTreeSet::from([0]));
        assert_eq!(pane.invalid_count(), 1);
        pane.toggle_row(2);
        assert!(pane.checked.contains(&2));
        assert_eq!(pane.selected_invalid_count(), 0);
        pane.toggle_row(2);
        assert!(pane.checked.is_empty());
    }

    #[test]
    fn pauses_stand_where_they_are_heard() {
        let rows = rows();
        assert_eq!(rows.len(), 4);
        assert!(matches!(rows[0].pieces.as_slice(), [Piece::Pause(_)]));
        assert!(matches!(rows[2].pieces.as_slice(), [Piece::Pause(_)]));
        assert_eq!(rows[0].at, Tick::ZERO, "the first row is the opening pause");
        assert_eq!(rows[1].pieces.len(), 2);
        assert_eq!(rows[3].pieces.len(), 3);
    }

    #[test]
    fn visible_pause_start_and_playback_follow_caption_without_moving_cut() {
        let mut pane = TranscriptPane {
            rows: rows(),
            shown: true,
            ..Default::default()
        };
        pane.caption_ends
            .insert(pane.rows[1].at, doc_view::tick(2.13));
        let row = &pane.rows[2];
        assert_eq!(pane.display_start(row), doc_view::tick(2.13));
        assert_eq!(row.at, doc_view::tick(2.0));
        assert!((pane.pause_length(row.at, doc_view::tick(4.9)) - 2.87).abs() < 1e-6);
        assert_eq!(pane.playing(2.08).unwrap().0, 1);
        assert_eq!(pane.playing(2.15).unwrap().0, 2);
        pane.caption_ends
            .insert(pane.rows[1].at, doc_view::tick(2.1));
        assert_eq!(pane.playing(2.1), Some((2, 0)));
    }

    #[test]
    fn disjoint_checks_do_not_include_intervening_speech() {
        let mut pane = TranscriptPane {
            rows: rows(),
            ..TranscriptPane::default()
        };
        pane.checked = pane.invalid_indices();
        assert_eq!(pane.selected_invalid_count(), 2);
        assert_eq!(selected_pieces(&pane), 2);
        pane.toggle_row(0);
        pane.toggle_row(3);
        assert_eq!(pane.selected_invalid_count(), 1);
        assert_eq!(selected_pieces(&pane), 4);
    }

    #[test]
    fn chinese_short_pauses_do_not_orphan_particles_or_split_compounds() {
        let lines = [Line {
            words: vec![
                word(0, 0.0, "大家"),
                word(1, 0.4, "一起"),
                word(2, 0.8, "學"),
                word(3, 1.5, "習"),
                word(4, 2.0, "吧？"),
            ],
        }];
        let rows = sentences::lay(&lines, &[], &[], None);
        assert_eq!(
            rows.iter().map(Row::text).collect::<String>(),
            "大家一起學習吧？"
        );
        assert!(rows.last().unwrap().text().ends_with("學習吧？"));
    }

    #[test]
    fn character_timed_clauses_keep_quantities_and_suffixes_together() {
        let source = "完成注册只需两步即可在五分钟内体验一下新功能。";
        let line = Line {
            words: source
                .trim_end_matches('。')
                .chars()
                .enumerate()
                .map(|(i, ch)| {
                    let mut item = word(i, i as f64 * 0.21, &ch.to_string());
                    item.to = doc_view::tick((i + 1) as f64 * 0.21);
                    if ch == '能' {
                        item.text.push('。');
                    }
                    item
                })
                .collect(),
        };
        let rows = sentences::lay(std::slice::from_ref(&line), &[], &[], None);
        let text: Vec<_> = rows.iter().map(Row::text).collect();
        assert_eq!(text.concat(), source);
        assert!(text.iter().any(|s| s.contains("两步")), "{text:?}");
        assert!(text.iter().any(|s| s.contains("五分钟")), "{text:?}");
        assert!(text.iter().any(|s| s.contains("体验一下")), "{text:?}");
        assert_eq!(line.words.last().unwrap().text, "能。");
    }

    #[test]
    fn chinese_search_crosses_word_and_row_boundaries() {
        let lines = [Line {
            words: vec![word(0, 0.0, "學習"), word(1, 0.5, "剪"), word(2, 1.4, "輯")],
        }];
        let rows = sentences::lay(&lines, &[], &[], None);
        assert_eq!(found(&rows, "剪辑"), [((0, 1), (1, 0))]);
        assert_eq!(lines[0].words[2].text, "輯");
    }

    #[derive(serde::Deserialize)]
    struct Annotation {
        // Half-open intervals in timeline seconds, independent of source speed.
        protected: Vec<(f64, f64)>,
    }

    impl Annotation {
        fn overlaps(&self, plan: &Plan, duration: Tick) -> usize {
            let protected: Vec<_> = self
                .protected
                .iter()
                .map(|&(x, y)| {
                    let x = Tick::from_display_seconds(x).unwrap();
                    let y = Tick::from_display_seconds(y).unwrap();
                    assert!(Tick::ZERO <= x && x < y && y <= duration);
                    (x, y)
                })
                .collect();
            plan.spans
                .iter()
                .filter(|&&(a, b)| {
                    assert!(Tick::ZERO <= a && a < b && b <= duration);
                    protected.iter().any(|&(x, y)| a < y && b > x)
                })
                .count()
        }
    }

    fn batch_plan(pane: &mut TranscriptPane, doc: &Model) -> Plan {
        pane.checked = pane.invalid_indices();
        let main = pane.strike(doc);
        pane.checked.clear();
        pane.select_suggestions(7); // Review action 20, all categories enabled.
        assert_eq!(pane.strike(doc), main);
        main
    }

    #[test]
    fn both_batch_plans_respect_annotations_down_to_one_frame() {
        let opened = manuscript::tests::source_project();
        let doc = opened.document.tables();
        let seq = doc_view::showing(doc).unwrap();
        let clip = transcript::clips(doc, seq)[0].0;
        let rows = rows();
        let pause = |i: usize| {
            Some(Plan {
                clips: vec![clip],
                spans: vec![(rows[i].pieces[0].from(), rows[i].pieces[0].to())],
            })
        };
        let mut pane = TranscriptPane {
            pauses: pause(0),
            review_pauses: pause(2),
            rows,
            ..Default::default()
        };
        let labels: Annotation =
            serde_json::from_str(r#"{"protected":[[0.9,1.9],[2.0,4.9]]}"#).unwrap();
        let mut plan = batch_plan(&mut pane, doc);
        assert_eq!(plan.spans, [(Tick::ZERO, doc_view::tick(0.9))]);
        let duration = doc_view::duration(doc);
        assert_eq!(labels.overlaps(&plan, duration), 0);
        pane.refresh_fillers(doc);
        field_tests::verify_batches(&mut pane, &opened.document, &plan, |candidate| {
            assert_eq!(labels.overlaps(candidate, duration), 0);
        });
        plan.spans[0].1 += doc.sequences.get(seq).unwrap().frame.rate.span(1).unwrap();
        assert_eq!(labels.overlaps(&plan, duration), 1);
    }

    // CONCAT_TEST_CASES points to a JSON map of case keys to annotations.
    // Each key names a sibling <key>.concat project in this cache group.
    #[test]
    #[ignore = "requires locally annotated projects and their cached transcripts"]
    fn check_cached_batch_annotations() {
        let path = std::path::PathBuf::from(std::env::var_os("CONCAT_TEST_CASES").unwrap());
        let cases: BTreeMap<String, Annotation> =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let model = std::env::var("CONCAT_TEST_MODEL").unwrap();
        let language = std::env::var("CONCAT_TEST_LANGUAGE").unwrap_or_else(|_| "zh".into());
        let language = (language != "auto").then_some(language.as_str());
        let transcriber = populate();
        let (mut labelled, mut cuts, mut overlaps) = (0, 0, 0);
        let (mut intervals, mut labelled_cuts, mut review, mut review_overlaps) = (0, 0, 0, 0);
        let (mut lines, mut short_lines, mut empty) = (0, 0, 0);
        for (key, labels) in &cases {
            assert!(!key.is_empty() && !key.contains(['/', '\\', ':']));
            let data = std::fs::read(path.with_file_name(format!("{key}.concat"))).unwrap();
            let opened = concat_doc::file::read(&data).unwrap();
            let doc = opened.document.tables();
            let facts = cached_facts(doc, &model, language, transcriber.as_ref());
            let mut pane = TranscriptPane {
                recognition: Some((model.clone(), language.map(str::to_owned))),
                facts,
                ..Default::default()
            };
            pane.lay_document(doc, language, None);
            assert_eq!(pane.checked, pane.invalid_indices());
            empty += usize::from(pane.said().next().is_none());
            for row in &pane.rows {
                let len = row.text().chars().filter(|c| !c.is_whitespace()).count();
                lines += usize::from(len > 0);
                short_lines += usize::from((1..=2).contains(&len));
            }
            let plan = batch_plan(&mut pane, doc);
            let duration = doc_view::duration(doc);
            let manual = pane.review_pauses.as_ref().unwrap();
            review += manual.spans.len();
            review_overlaps += labels.overlaps(manual, duration);
            intervals += labels.protected.len();
            if !labels.protected.is_empty() {
                labelled_cuts += plan.spans.len();
            }
            labelled += usize::from(!labels.protected.is_empty());
            cuts += plan.spans.len();
            overlaps += labels.overlaps(&plan, duration);
            field_tests::verify_batches(&mut pane, &opened.document, &plan, |candidate| {
                assert_eq!(labels.overlaps(candidate, duration), 0);
            });
        }
        println!(
            "concat={} model={model} samples={} labelled={labelled} cuts={cuts} overlaps={overlaps} \
             intervals={intervals} labelled_cuts={labelled_cuts} review={review} \
             review_overlaps={review_overlaps} lines={lines} short_lines={short_lines} empty={empty}",
            env!("CARGO_PKG_VERSION"),
            cases.len()
        );
        assert!(labelled > 0, "no protected intervals in group");
        assert!(lines > 0, "no recognized text in group");
        assert_eq!(overlaps, 0);
    }

    #[test]
    #[ignore = "requires a local project and its cached transcript"]
    fn preview_cached_transcript() {
        let path = std::env::var("CONCAT_TEST_PROJECT").unwrap();
        let model = std::env::var("CONCAT_TEST_MODEL").unwrap_or_else(|_| "small".into());
        let language = std::env::var("CONCAT_TEST_LANGUAGE").unwrap_or_else(|_| "zh".into());
        let language = (language != "auto").then_some(language.as_str());
        let opened = concat_doc::file::read(&std::fs::read(path).unwrap()).unwrap();
        let doc = opened.document.tables();
        let sequence = doc_view::showing(doc).unwrap();
        let facts = cached_facts(doc, &model, language, populate().as_ref());
        let hints = sentences::hints(doc, sequence);
        let sv = model == concat_speech::sensevoice::ID;
        let aligned = alignment::aligned(doc, sequence, &facts, &hints, language, sv);
        let settings = TranscriptPane::default().settings;
        let (lines, pauses, review_pauses, rows) =
            review_rows(doc, sequence, &aligned, &settings, &hints, sv, language);
        assert!(!lines.is_empty());
        let expected: Vec<_> = lines
            .iter()
            .flat_map(|line| line.words.iter().map(|w| w.spot))
            .collect();
        let mut pane = TranscriptPane {
            review_repeats: invalid::review_repeats(doc, &aligned, &lines),
            rows,
            pauses: Some(pauses.clone()),
            review_pauses: Some(review_pauses),
            aligned,
            hints,
            facts,
            ..TranscriptPane::default()
        };
        manuscript::restore(doc, sequence, &mut pane.rows);
        pane.caption_ends = timing::caption_ends(
            doc,
            sequence,
            &pane.rows,
            &pane.aligned,
            sv && pane.hints.is_empty(),
        );
        let actual: Vec<_> = pane.said().map(|(_, w)| w.spot).collect();
        assert_eq!(actual, expected);
        let cut = batch_plan(&mut pane, doc);
        assert!(
            pauses
                .spans
                .iter()
                .all(|(a, b)| cut.spans.iter().any(|(x, y)| x <= a && y >= b))
        );
        println!(
            "checked {} pauses {} saved {:.3}",
            pane.checked.len(),
            pauses.spans.len(),
            seconds(cut.saved())
        );
        for &(a, b) in &pane.review_pauses.as_ref().unwrap().spans {
            println!(
                "listen-span {:.6} {:.6}",
                doc_view::secs(a),
                doc_view::secs(b)
            );
        }
        for &(a, b) in &cut.spans {
            assert!(a < b && b <= doc_view::duration(doc));
            println!("cut-span {:.6} {:.6}", doc_view::secs(a), doc_view::secs(b));
        }
        // Independently count occupied tracks. Empty tracks still exercise the
        // full positive path below, as does a single editable transcript.
        let occupied = doc
            .lanes
            .index()
            .of(sequence)
            .filter(|(id, _)| {
                let lane = doc.lanes.get(*id).unwrap();
                lane.visible
                    && lane.captions.is_some()
                    && doc.items.index().on_lane(*id).next().is_some()
            })
            .count();
        let mut edited = pane.rows.clone();
        let row = edited.iter_mut().find(|r| !r.text().is_empty()).unwrap();
        let mut text = row.text();
        text.push(if text.ends_with('!') { '?' } else { '!' });
        *row = row.corrected(&text).unwrap();
        row.marks.insert(0);
        let sync = manuscript::sync(doc, sequence, &pane.rows, &edited, &pane.caption_ends);
        if occupied > 1 {
            assert!(manuscript::publish(doc, sequence, &pane.rows, &pane.caption_ends).is_none());
            assert!(sync.is_none(), "must not overwrite multiple caption tracks");
            assert!(std::env::var_os("CONCAT_TEST_OUTPUT").is_none());
            assert!(std::env::var_os("CONCAT_TEST_MIX_DIR").is_none());
            println!("protected {occupied} visible caption tracks against publication and editing");
            return;
        }
        if let Some(path) = std::env::var_os("CONCAT_TEST_OUTPUT") {
            use std::io::Write;
            let publish =
                manuscript::publish(doc, sequence, &pane.rows, &pane.caption_ends).unwrap();
            let (original, _) = made(&opened.document, &publish).unwrap();
            std::fs::File::create_new(path)
                .unwrap()
                .write_all(concat_doc::file::write(&original).as_bytes())
                .unwrap();
        }
        let command = sync.expect("can publish or update the reviewed video");
        let (updated, _) = made(&opened.document, &command).expect("valid native captions");
        let saved = concat_doc::file::write(&updated);
        let reopened = concat_doc::file::read(saved.as_bytes()).unwrap();
        let active = reopened.document.tables();
        let mut last_end = Tick::ZERO;
        for (_, start, end) in active
            .lanes
            .index()
            .of(sequence)
            .filter(|(lane, _)| manuscript::review_lane(active, *lane))
            .flat_map(|(lane, _)| active.items.index().on_lane(lane))
        {
            assert!(last_end <= start && start < end && end <= doc_view::duration(active));
            println!(
                "cue {:.4} {:.4}",
                doc_view::secs(start),
                doc_view::secs(end)
            );
            last_end = end;
        }
        let mut projected = pane.rows.clone();
        manuscript::restore(active, sequence, &mut projected);
        assert_eq!(
            projected, edited,
            "saved words and character emphasis survive reload"
        );
        assert_eq!(doc_view::duration(doc), doc_view::duration(active));
        if pane.hints.is_empty() {
            let correction =
                manuscript::sync(active, sequence, &edited, &pane.rows, &pane.caption_ends)
                    .expect("sync proofreading in place");
            let (synced, _) = made(&reopened.document, &correction).expect("native in-place edit");
            let Some(command) = pane.strike(synced.tables()).command() else {
                assert!(cut.spans.is_empty());
                return;
            };
            let (trimmed, _) = made(&synced, &command).expect("trim with captions");
            let doc = trimmed.tables();
            // Optional listening fixture including independent audio tracks.
            // The native WAV mixer follows actual rippled clip offsets, rather
            // than stitching the label intervals together outside the editor.
            if sv && let Some(dir) = std::env::var_os("CONCAT_TEST_MIX_DIR") {
                let dir = Path::new(&dir);
                std::fs::create_dir(dir).expect("use a new directory for listening samples");
                let render = |model: &Model, name: &str| {
                    let clips = concat_export::flatten::clips_of(model, sequence, None, None);
                    let audio: Vec<_> = clips
                        .iter()
                        .filter(|c| {
                            use concat_export::ClipKind;
                            !c.muted && matches!(c.kind, ClipKind::Video | ClipKind::Audio)
                        })
                        .flat_map(concat_export::audio_pieces)
                        .collect();
                    assert!(!audio.is_empty());
                    concat_media::audio::mix_to_file(
                        &audio,
                        doc_view::secs(doc_view::duration(model)),
                        &dir.join(name),
                    )
                    .unwrap();
                };
                render(doc, "selected.wav");
                render(synced.tables(), "control.wav");
            }
            let (_, _, _, mut rows) =
                review_rows(doc, sequence, &pane.aligned, &settings, &[], sv, language);
            manuscript::restore(doc, sequence, &mut rows);
            if let Some(first) = rows.iter().position(|r| !r.text().is_empty()) {
                let mut changed = rows.clone();
                let mut text = rows[first].text();
                text.push('!');
                changed[first] = rows[first].corrected(&text).unwrap();
                assert!(
                    manuscript::sync(doc, sequence, &rows, &changed, &BTreeMap::new()).is_some(),
                    "kept captions remain editable"
                );
            }
        }
    }

    #[test]
    fn mixed_sentence_only_selects_hesitation_and_correction_disarms_it() {
        let mut line = Line {
            words: vec![word(0, 0.0, "大家"), word(1, 0.4, "嗯"), word(2, 0.8, "好")],
        };
        line.words[1].filler = Some(Kind::Hesitation);
        let mut rows = sentences::lay(&[line], &[], &[], None);
        invalid::isolate(&mut rows);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1].suggestion(), Some(Kind::Hesitation));
        assert!(!rows[1].corrected("真").unwrap().invalid());
        let mut pane = TranscriptPane {
            rows,
            ..Default::default()
        };
        pane.checked = pane.invalid_indices();
        assert_eq!(selected_pieces(&pane), 1);
        assert_eq!(pane.checked, BTreeSet::from([1]));
    }

    #[test]
    fn trimmed_retake_is_not_suggested_for_removal() {
        let mut lines = [Line {
            words: vec![
                word(0, 0.0, "明天"),
                word(1, 0.4, "嗯"),
                word(2, 0.8, "明天"),
            ],
        }];
        lines[0].words[0].filler = Some(Kind::Repeat);
        lines[0].words[1].filler = Some(Kind::Hesitation);
        invalid::visible_repeats(&mut lines);
        assert_eq!(lines[0].words[0].filler, Some(Kind::Repeat));
        lines[0].words.pop();
        invalid::visible_repeats(&mut lines);
        assert_eq!(lines[0].words[0].filler, None);
    }

    #[test]
    fn caption_smoothing_preserves_pause_and_source_identity() {
        let mut a = word(0, 0.0, "大");
        a.to = doc_view::tick(0.12);
        let b = word(1, 0.12, "家");
        let c = word(2, 0.68, "好");
        let mut rows = vec![Row {
            at: a.from,
            pieces: vec![
                Piece::Said(a.clone()),
                Piece::Said(b),
                Piece::Said(c.clone()),
            ],
            marks: BTreeSet::new(),
        }];
        alignment::caption_times(&mut rows);
        let pieces = &rows[0].pieces;
        assert!(pieces[0].to() > a.to && pieces[0].to() <= doc_view::tick(0.18));
        assert_eq!(pieces[0].to(), pieces[1].from());
        assert_eq!(pieces[2].from(), c.from);
        assert!(matches!(&pieces[0],Piece::Said(w) if w.spot==a.spot));
    }

    #[test]
    fn each_pause_is_its_own_row() {
        let rows = rows();
        let pause_rows: Vec<_> = rows
            .iter()
            .filter(|row| matches!(row.pieces.as_slice(), [Piece::Pause(_)]))
            .collect();
        assert_eq!(pause_rows.len(), 2);
        assert!(pause_rows.iter().all(|row| row.pieces.len() == 1));
    }

    #[test]
    fn words_are_found_across_lines_as_they_are_typed() {
        let rows = rows();
        assert_eq!(found(&rows, ""), []);
        assert_eq!(found(&rows, "we"), [((1, 1), (1, 1)), ((3, 0), (3, 0))]);
        assert_eq!(found(&rows, "WE ca"), [((3, 0), (3, 1))]);
        assert_eq!(found(&rows, "we we cant g"), [((1, 1), (3, 2))]);
        assert_eq!(found(&rows, "gone"), []);
    }

    #[test]
    fn the_word_under_the_playhead_is_the_one_playing() {
        let pane = TranscriptPane {
            shown: true,
            rows: rows(),
            ..TranscriptPane::default()
        };
        assert_eq!(pane.playing(1.2), Some((1, 0)));
        assert_eq!(pane.playing(3.0), Some((2, 0)), "the pause");
        assert_eq!(pane.playing(5.6), Some((3, 1)));
        assert_eq!(pane.playing(9.0), None);
    }
}
