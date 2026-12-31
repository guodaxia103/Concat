// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Jareer Abdullah

//! The workspace's arrangement: a tree of splits and views, walked flat
//! for Slint, which has no recursion.

use std::collections::BTreeMap;

use crate::ui::{DockDivider, DockSide, PaneKind, SeatBox};

pub const SEAT_MIN_W: f32 = 240.0;
pub const SEAT_MIN_H: f32 = 140.0;
/// The floor that holds where the one above cannot: enough of a seat left to
/// find its corner button with, which is the only way back from a layout that
/// has been squeezed too far.
pub const SEAT_MIN_GRAB: f32 = 64.0;
/// The gutter between the halves of a split, and the margin round the lot.
pub const SEAT_GAP: f32 = 8.0;

/// Stable menu order. The settings file stores names, not these indices.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum LayoutPreset {
    Standard,
    PortraitLeft,
    PortraitRight,
    // Layouts saved before the picker existed have no "active" key.
    #[default]
    #[serde(alias = "classic")]
    Inspector,
    Timeline,
}

impl LayoutPreset {
    pub fn from_index(i: i32) -> Option<Self> {
        [
            Self::Standard,
            Self::PortraitLeft,
            Self::PortraitRight,
            Self::Inspector,
            Self::Timeline,
        ]
        .get(i as usize)
        .copied()
    }

    pub fn index(self) -> i32 {
        self as i32
    }

    /// Each preset starts with the same four views, placing the timeline
    /// under either a pair of views or the entire top row.
    pub fn build(self) -> Dock {
        use Dock::Leaf;
        use PaneKind::{Inspector, Media, Preview, Timeline};
        let over_timeline = |top| Dock::rows(0.58, top, Leaf(Timeline));
        let portrait_tools = || over_timeline(Dock::columns(0.69, Leaf(Media), Leaf(Inspector)));
        let media_preview = || Dock::columns(0.345, Leaf(Media), Leaf(Preview));
        match self {
            Self::Standard => Dock::columns(
                0.20,
                Leaf(Media),
                over_timeline(Dock::columns(0.74, Leaf(Preview), Leaf(Inspector))),
            ),
            Self::PortraitLeft => Dock::columns(0.325, Leaf(Preview), portrait_tools()),
            Self::PortraitRight => Dock::columns(0.675, portrait_tools(), Leaf(Preview)),
            Self::Inspector => default_dock(),
            Self::Timeline => over_timeline(Dock::columns(0.79, media_preview(), Leaf(Inspector))),
        }
    }

    /// Stash the live wide dock even when the last drag has not yet been
    /// written to settings. Only inactive docks belong in the map.
    pub fn switch(
        &mut self,
        wide: &mut Dock,
        variants: &mut BTreeMap<Self, SavedDock>,
        next: Self,
    ) -> bool {
        if *self == next {
            return false;
        }
        variants.insert(*self, wide.to_saved());
        *wide = variants
            .remove(&next)
            .as_ref()
            .and_then(Dock::from_saved)
            .unwrap_or_else(|| next.build());
        *self = next;
        true
    }
}

pub enum Dock {
    /// One view, filling its box.
    Leaf(PaneKind),
    /// Two nodes and the gutter between them. `columns` means side by side,
    /// which is a vertical gutter dragged left and right; `ratio` is the share
    /// of the usable extent — the box less the gutter — that the first takes.
    Split {
        columns: bool,
        ratio: f32,
        first: Box<Dock>,
        second: Box<Dock>,
    },
}

impl Dock {
    fn columns(ratio: f32, first: Dock, second: Dock) -> Self {
        Self::Split {
            columns: true,
            ratio,
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    fn rows(ratio: f32, first: Dock, second: Dock) -> Self {
        Self::Split {
            columns: false,
            ratio,
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    /// Minimum span along one axis, including all nested gutters. The
    /// media library needs space for its navigation and the resource list.
    fn minimum(&self, across: bool) -> f32 {
        match self {
            Self::Leaf(_) if !across => SEAT_MIN_H,
            Self::Leaf(PaneKind::Media) => 300.0,
            Self::Leaf(_) => SEAT_MIN_W,
            Self::Split {
                columns,
                first,
                second,
                ..
            } => {
                let a = first.minimum(across);
                let b = second.minimum(across);
                if *columns == across {
                    a + SEAT_GAP + b
                } else {
                    a.max(b)
                }
            }
        }
    }

    pub fn leaf(kind: PaneKind) -> Box<Dock> {
        Box::new(Dock::Leaf(kind))
    }

    /// The node a path names, following each step into the first branch or the
    /// second. A path that runs past a leaf stops there, which cannot happen
    /// for a path this module produced.
    pub fn at(&self, path: &[bool]) -> &Dock {
        let Some((step, rest)) = path.split_first() else {
            return self;
        };
        match self {
            Dock::Split { first, second, .. } => {
                if *step {
                    second.at(rest)
                } else {
                    first.at(rest)
                }
            }
            leaf => leaf,
        }
    }

    pub fn at_mut(&mut self, path: &[bool]) -> &mut Dock {
        let Some((step, rest)) = path.split_first() else {
            return self;
        };
        match self {
            Dock::Split { first, second, .. } => {
                if *step {
                    second.at_mut(rest)
                } else {
                    first.at_mut(rest)
                }
            }
            leaf => leaf,
        }
    }

    /// The path to the nth leaf, counted in the same walk `lay_out` uses — so
    /// the number a seat carries and the number a drop reports are the same
    /// number. Paths rather than indices for the editing below, because an
    /// index is invalidated by a change elsewhere in the tree and a path is
    /// only invalidated by a change on its own way down.
    pub fn leaf_path(&self, index: usize) -> Option<Vec<bool>> {
        fn walk(node: &Dock, want: usize, seen: &mut usize, path: &mut Vec<bool>) -> bool {
            match node {
                Dock::Leaf(_) => {
                    if *seen == want {
                        return true;
                    }
                    *seen += 1;
                    false
                }
                Dock::Split { first, second, .. } => {
                    path.push(false);
                    if walk(first, want, seen, path) {
                        return true;
                    }
                    path.pop();
                    path.push(true);
                    if walk(second, want, seen, path) {
                        return true;
                    }
                    path.pop();
                    false
                }
            }
        }
        let (mut seen, mut path) = (0, Vec::new());
        walk(self, index, &mut seen, &mut path).then_some(path)
    }

    /// The same for the nth split — parent before children, which is the order
    /// `lay_out` numbers the gutters in.
    pub fn split_path(&self, index: usize) -> Option<Vec<bool>> {
        fn walk(node: &Dock, want: usize, seen: &mut usize, path: &mut Vec<bool>) -> bool {
            let Dock::Split { first, second, .. } = node else {
                return false;
            };
            if *seen == want {
                return true;
            }
            *seen += 1;
            path.push(false);
            if walk(first, want, seen, path) {
                return true;
            }
            path.pop();
            path.push(true);
            if walk(second, want, seen, path) {
                return true;
            }
            path.pop();
            false
        }
        let (mut seen, mut path) = (0, Vec::new());
        walk(self, index, &mut seen, &mut path).then_some(path)
    }

    /// Whether a view of this kind is anywhere in the tree.
    pub fn contains(&self, kind: PaneKind) -> bool {
        match self {
            Dock::Leaf(held) => *held == kind,
            Dock::Split { first, second, .. } => first.contains(kind) || second.contains(kind),
        }
    }

    /// Where the first view of this kind is, as a path from the root.
    pub fn path_of(&self, kind: PaneKind) -> Option<Vec<bool>> {
        match self {
            Dock::Leaf(held) => (*held == kind).then(Vec::new),
            Dock::Split { first, second, .. } => {
                let (step, mut path) = match first.path_of(kind) {
                    Some(path) => (false, path),
                    None => (true, second.path_of(kind)?),
                };
                path.insert(0, step);
                Some(path)
            }
        }
    }

    pub fn kind_at(&self, index: usize) -> Option<PaneKind> {
        match self.at(&self.leaf_path(index)?) {
            Dock::Leaf(kind) => Some(*kind),
            _ => None,
        }
    }

    /// Turn one leaf into a split, with a new view on the named side of it.
    /// Half and half: the seat being split is the only thing that knows how
    /// much room there is, and half of it is the answer that needs no rule.
    pub fn split_leaf(&mut self, path: &[bool], kind: PaneKind, side: DockSide) {
        let node = self.at_mut(path);
        let existing = Box::new(std::mem::replace(node, Dock::Leaf(kind)));
        let (columns, first, second) = match side {
            DockSide::Left => (true, Dock::leaf(kind), existing),
            DockSide::Right => (true, existing, Dock::leaf(kind)),
            DockSide::Top => (false, Dock::leaf(kind), existing),
            _ => (false, existing, Dock::leaf(kind)),
        };
        *node = Dock::Split {
            columns,
            ratio: 0.5,
            first,
            second,
        };
    }

    /// Take a leaf out, and let its sibling take the space — the split it was
    /// half of stops existing. A path with nothing above it is the whole tree,
    /// which cannot be removed: a window with no seats has nowhere to put
    /// anything back.
    pub fn remove_leaf(&mut self, path: &[bool]) {
        let Some((last, above)) = path.split_last() else {
            return;
        };
        let parent = self.at_mut(above);
        let survivor = match parent {
            Dock::Split { first, second, .. } => {
                let keep = if *last { first } else { second };
                std::mem::replace(keep.as_mut(), Dock::Leaf(PaneKind::Media))
            }
            _ => return,
        };
        *parent = survivor;
    }
}

/// The tree walked flat: a box per view, a box per gutter.
#[derive(Default)]
pub struct DockLayout {
    pub seats: Vec<SeatBox>,
    pub dividers: Vec<DockDivider>,
    presses: Vec<DividerPress>,
}

impl DockLayout {
    /// Snapshot this gutter before the first pointer movement.
    pub fn divider_press(&self, index: i32) -> Option<DividerPress> {
        self.presses.get(usize::try_from(index).ok()?).copied()
    }
}

/// The preferred split can lie outside the range the window can show.
/// Keep both positions for the whole gesture, even as the dock is redrawn.
#[derive(Clone, Copy)]
pub struct DividerPress {
    index: usize,
    preferred: f32,
    head: f32,
    usable: f32,
    lower: f32,
    upper: f32,
}

impl DividerPress {
    /// Slint sends the total displacement since the press in logical pixels.
    pub fn drag(self, dock: &mut Dock, index: i32, delta: f32) {
        if index != self.index as i32 || self.usable <= 0.0 || !delta.is_finite() {
            return;
        }
        let Some(path) = dock.split_path(self.index) else {
            return;
        };
        if let Dock::Split { ratio, .. } = dock.at_mut(&path) {
            let moved = (self.head + delta).clamp(self.lower, self.upper);
            *ratio = if moved == self.head {
                self.preferred
            } else {
                moved / self.usable
            };
        }
    }
}

/// One view with the whole box to itself, edge to edge: no gutters, since
/// there is nothing to stand apart from. What the full-screen preview shows
/// in place of the arrangement, which it leaves alone. Nothing for a box
/// with no size yet.
pub fn alone(kind: PaneKind, width: f32, height: f32) -> DockLayout {
    let mut out = DockLayout::default();
    if width > 0.0 && height > 0.0 {
        out.seats.push(SeatBox {
            index: 0,
            kind,
            x: 0.0,
            y: 0.0,
            width,
            height,
        });
    }
    out
}

pub fn lay_out(node: &Dock, bounds: (f32, f32, f32, f32), out: &mut DockLayout) {
    place(node, bounds, out, false);
}

/// Keep each pane usable where space permits, leaving the stored ratio
/// intact so enlarging the window restores the chosen proportions.
pub fn lay_out_constrained(node: &Dock, bounds: (f32, f32, f32, f32), out: &mut DockLayout) {
    place(node, bounds, out, true);
}

fn place(node: &Dock, (x, y, w, h): (f32, f32, f32, f32), out: &mut DockLayout, constrain: bool) {
    match node {
        Dock::Leaf(kind) => out.seats.push(SeatBox {
            index: out.seats.len() as i32,
            kind: *kind,
            x,
            y,
            width: w.max(0.0),
            height: h.max(0.0),
        }),
        Dock::Split {
            columns,
            ratio,
            first,
            second,
        } => {
            // The slot is taken before the children are walked, so a gutter's
            // number is its split's position in a parent-first walk — which is
            // what `split_path` counts and what a drag reports back.
            let index = out.dividers.len();
            out.dividers.push(DockDivider::default());
            let along = if *columns { w } else { h };
            let usable = (along - SEAT_GAP).max(0.0);
            let mut head = (usable * ratio).clamp(0.0, usable);
            let (mut lower, mut upper) = if constrain {
                (first.minimum(*columns), usable - second.minimum(*columns))
            } else {
                let floor = if *columns { SEAT_MIN_W } else { SEAT_MIN_H };
                (floor, usable - floor)
            };
            if lower > upper {
                lower = SEAT_MIN_GRAB.min(usable / 2.0);
                upper = usable - lower;
            } else if constrain {
                head = head.clamp(lower, upper);
            }
            // A squeezed or compact pane may already be smaller than the
            // grab limit. Let it grow without jumping on the first move.
            out.presses.push(DividerPress {
                index,
                preferred: *ratio,
                head,
                usable,
                lower: lower.min(head),
                upper: upper.max(head),
            });
            out.dividers[index] = if *columns {
                DockDivider {
                    index: index as i32,
                    columns: true,
                    x: x + head,
                    y,
                    width: SEAT_GAP,
                    height: h.max(0.0),
                }
            } else {
                DockDivider {
                    index: index as i32,
                    columns: false,
                    x,
                    y: y + head,
                    width: w.max(0.0),
                    height: SEAT_GAP,
                }
            };

            if *columns {
                place(first, (x, y, head, h), out, constrain);
                place(
                    second,
                    (x + head + SEAT_GAP, y, usable - head, h),
                    out,
                    constrain,
                );
            } else {
                place(first, (x, y, w, head), out, constrain);
                place(
                    second,
                    (x, y + head + SEAT_GAP, w, usable - head),
                    out,
                    constrain,
                );
            }
        }
    }
}

/// Concat's original arrangement: the inspector a column down the
/// whole right side, and in the rest the library and the monitor across the
/// top and the timeline under both of them. The inspector is the tallest
/// thing in the window - a stack of sections that would otherwise scroll -
/// and the timeline gives up its right end to it, which is the end with
/// nothing on it yet. About 0.22 of the width to the inspector and 0.25 to
/// the library, which is 0.32 of what is left once the inspector has had
/// its share; the timeline takes the lower 0.4 of the height.
pub fn default_dock() -> Dock {
    Dock::Split {
        columns: true,
        ratio: 0.78,
        first: Box::new(Dock::Split {
            columns: false,
            ratio: 0.6,
            first: Box::new(Dock::Split {
                columns: true,
                ratio: 0.32,
                first: Dock::leaf(PaneKind::Media),
                second: Dock::leaf(PaneKind::Preview),
            }),
            // The timeline, whose VU meters are a column at its own right
            // edge (see vu-meter.slint) rather than a seat of their own.
            second: Dock::leaf(PaneKind::Timeline),
        }),
        second: Dock::leaf(PaneKind::Inspector),
    }
}

/// A dock as the settings file keeps it between runs: the same tree, with
/// each view by name, so a view renamed or added later fails one layout
/// and never the whole file.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SavedDock {
    Pane(String),
    Split {
        columns: bool,
        ratio: f32,
        first: Box<SavedDock>,
        second: Box<SavedDock>,
    },
}

/// Deeper than any arrangement a person builds by hand; a file claiming
/// more is not one Concat wrote.
const SAVED_DEPTH: usize = 24;

fn pane_name(kind: PaneKind) -> &'static str {
    match kind {
        PaneKind::Media => "media",
        PaneKind::Preview => "preview",
        PaneKind::Inspector => "inspector",
        PaneKind::Timeline => "timeline",
        PaneKind::Keyframes => "keyframes",
        PaneKind::Speech => "speech",
    }
}

fn pane_of(name: &str) -> Option<PaneKind> {
    Some(match name {
        "media" => PaneKind::Media,
        "preview" => PaneKind::Preview,
        "inspector" => PaneKind::Inspector,
        "timeline" => PaneKind::Timeline,
        "keyframes" => PaneKind::Keyframes,
        "speech" => PaneKind::Speech,
        _ => return None,
    })
}

impl Dock {
    pub fn to_saved(&self) -> SavedDock {
        match self {
            Dock::Leaf(kind) => SavedDock::Pane(pane_name(*kind).to_owned()),
            Dock::Split {
                columns,
                ratio,
                first,
                second,
            } => SavedDock::Split {
                columns: *columns,
                ratio: *ratio,
                first: Box::new(first.to_saved()),
                second: Box::new(second.to_saved()),
            },
        }
    }

    /// The dock a saved one describes, or None when any of it does not read:
    /// a view this build does not know, a ratio that is not a number, a tree
    /// deeper than a hand could make. A ratio is pulled back inside the
    /// gutter's reach, so a seat cannot come back squeezed to nothing.
    pub fn from_saved(saved: &SavedDock) -> Option<Dock> {
        fn build(saved: &SavedDock, depth: usize) -> Option<Dock> {
            if depth > SAVED_DEPTH {
                return None;
            }
            Some(match saved {
                SavedDock::Pane(name) => Dock::Leaf(pane_of(name)?),
                SavedDock::Split {
                    columns,
                    ratio,
                    first,
                    second,
                } => {
                    if !ratio.is_finite() {
                        return None;
                    }
                    Dock::Split {
                        columns: *columns,
                        ratio: ratio.clamp(0.05, 0.95),
                        first: Box::new(build(first, depth + 1)?),
                        second: Box::new(build(second, depth + 1)?),
                    }
                }
            })
        }
        build(saved, 0)
    }
}

/// The top edge of a row, measured down the stack from the first lane.
/// The dock a narrow window shows: the monitor over the timeline, and
/// nothing beside either. The library and the inspector are a switch away
/// on each seat - see `PaneSwitcher` - which on a phone is how they are
/// reached in every editor: one at a time, in the space the picture had.
pub fn compact_dock() -> Dock {
    Dock::Split {
        columns: false,
        ratio: 0.5,
        first: Dock::leaf(PaneKind::Preview),
        second: Dock::leaf(PaneKind::Timeline),
    }
}

pub fn row_top(heights: &[f32], row: i32) -> f32 {
    heights.iter().take(row.max(0) as usize).sum()
}

/// The row a point down the stack falls in, clamped to the stack.
pub fn row_at(heights: &[f32], y: f32) -> i32 {
    let mut top = 0.0;
    for (row, height) in heights.iter().enumerate() {
        top += height;
        if y < top {
            return row as i32;
        }
    }
    (heights.len() as i32 - 1).max(0)
}

/// The row whose top edge is nearest a point down the stack.
///
/// What a *move* wants, and not the same question as `row_at`: dragging a clip
/// halfway into the lane below should put it there, which is the rounding the
/// old `delta / lane-height` did for free back when every lane was one height.
pub fn nearest_row(heights: &[f32], y: f32) -> i32 {
    let (mut top, mut best, mut best_distance) = (0.0_f32, 0_i32, f32::MAX);
    for (row, height) in heights.iter().enumerate() {
        let distance = (top - y).abs();
        if distance < best_distance {
            best_distance = distance;
            best = row as i32;
        }
        top += height;
    }
    best
}

#[cfg(test)]
mod saved_tests {
    use super::*;

    #[test]
    fn each_layout_anchors_the_expected_pane_and_maps_to_its_menu_row() {
        use LayoutPreset::*;
        let anchors = [
            (Standard, PaneKind::Media, true),
            (PortraitLeft, PaneKind::Preview, true),
            (PortraitRight, PaneKind::Preview, false),
            (Inspector, PaneKind::Inspector, false),
            (Timeline, PaneKind::Timeline, false),
        ];
        assert_eq!(LayoutPreset::from_index(-1), None);
        assert_eq!(LayoutPreset::from_index(anchors.len() as i32), None);
        for (i, (preset, anchor, left)) in anchors.into_iter().enumerate() {
            assert_eq!(LayoutPreset::from_index(i as i32), Some(preset));
            assert_eq!(preset.index(), i as i32);
            let dock = preset.build();
            let mut out = DockLayout::default();
            lay_out_constrained(&dock, (0.0, 0.0, 1680.0, 970.0), &mut out);
            assert_eq!((out.seats.len(), out.dividers.len()), (4, 3));
            for kind in [
                PaneKind::Media,
                PaneKind::Preview,
                PaneKind::Inspector,
                PaneKind::Timeline,
            ] {
                assert!(dock.contains(kind));
            }
            let seat = out.seats.iter().find(|s| s.kind == anchor).unwrap();
            if preset == Timeline {
                assert_eq!(seat.width, 1680.0);
                assert!(seat.y > 0.0);
            } else {
                assert_eq!(seat.height, 970.0);
                assert_eq!(seat.x == 0.0, left);
            }
        }
        assert_eq!(Inspector.build().to_saved(), default_dock().to_saved());
    }

    #[test]
    fn narrow_presets_keep_nested_panes_usable_without_altering_ratios() {
        for i in 0..=LayoutPreset::Timeline.index() {
            let dock = LayoutPreset::from_index(i).unwrap().build();
            let mut out = DockLayout::default();
            lay_out_constrained(&dock, (0.0, 0.0, 844.0, 300.0), &mut out);
            for seat in &out.seats {
                let floor = if seat.kind == PaneKind::Media {
                    300.0
                } else {
                    SEAT_MIN_W
                };
                assert!(seat.width >= floor && seat.height >= SEAT_MIN_H);
            }
        }

        let dock = LayoutPreset::Standard.build();
        let mut narrow = DockLayout::default();
        lay_out_constrained(&dock, (0.0, 0.0, 1008.0, 700.0), &mut narrow);
        assert_eq!(narrow.seats[0].width, 300.0);
        let mut wide = DockLayout::default();
        lay_out_constrained(&dock, (0.0, 0.0, 2008.0, 700.0), &mut wide);
        assert_eq!(wide.seats[0].width, 400.0);
        let mut squeezed = DockLayout::default();
        lay_out_constrained(&dock, (0.0, 0.0, 508.0, 200.0), &mut squeezed);
        assert_eq!(squeezed.seats[0].width, 100.0);
    }

    #[test]
    fn a_blocked_drag_preserves_the_preferred_width_after_reopening() {
        let layout = |dock: &Dock, width: f32| {
            let mut out = DockLayout::default();
            let inner = width - 2.0 * SEAT_GAP;
            lay_out_constrained(dock, (SEAT_GAP, SEAT_GAP, inner, 700.0), &mut out);
            out
        };
        let reopen = |dock: &Dock| {
            let json = serde_json::to_string(&dock.to_saved()).unwrap();
            Dock::from_saved(&serde_json::from_str(&json).unwrap()).unwrap()
        };
        let mut dock = LayoutPreset::Standard.build();
        let narrow = layout(&dock, 1024.0);
        assert_eq!(narrow.seats[0].width, 300.0);
        let press = narrow.divider_press(0).unwrap();
        press.drag(&mut dock, 0, -20.0);
        assert_eq!(layout(&reopen(&dock), 2024.0).seats[0].width, 400.0);
        press.drag(&mut dock, 0, 20.0);
        assert_eq!(layout(&reopen(&dock), 1024.0).seats[0].width, 320.0);
        press.drag(&mut dock, 0, 0.0);
        assert_eq!(layout(&reopen(&dock), 2024.0).seats[0].width, 400.0);
    }

    #[test]
    fn a_nested_divider_respects_both_subtrees_and_its_press_index() {
        let mut dock = LayoutPreset::Timeline.build();
        let saved = dock.to_saved();
        let mut out = DockLayout::default();
        lay_out_constrained(&dock, (0.0, 0.0, 1008.0, 700.0), &mut out);
        // The second gutter has media + preview on its left, inspector on its right.
        let press = out.divider_press(1).unwrap();
        assert_eq!(out.dividers[1].x, 760.0);
        press.drag(&mut dock, 0, -30.0);
        press.drag(&mut dock, 1, 20.0);
        assert_eq!(dock.to_saved(), saved);
        press.drag(&mut dock, 1, -1000.0);
        let mut moved = DockLayout::default();
        lay_out_constrained(&dock, (0.0, 0.0, 1008.0, 700.0), &mut moved);
        assert_eq!(moved.dividers[1].x, 300.0 + SEAT_GAP + SEAT_MIN_W);
        // Widening the window exposes a saved ratio hidden by the minimum.
        let mut wider = DockLayout::default();
        lay_out_constrained(&dock, (0.0, 0.0, 2008.0, 700.0), &mut wider);
        assert_eq!(wider.dividers[1].x, 2.0 * moved.dividers[1].x);
        press.drag(&mut dock, 1, 0.0);
        assert_eq!(dock.to_saved(), saved);
    }

    #[test]
    fn a_compact_row_keeps_its_grab_limit_when_short_of_space() {
        for (height, floor) in [(600.0, SEAT_MIN_H), (200.0, SEAT_MIN_GRAB), (80.0, 40.0)] {
            let mut dock = compact_dock();
            let bounds = (0.0, 0.0, 400.0, height + SEAT_GAP);
            let mut out = DockLayout::default();
            lay_out(&dock, bounds, &mut out);
            let press = out.divider_press(0).unwrap();
            for (delta, expected) in [
                (-height, floor),
                (height, height - floor),
                (0.0, height / 2.0),
            ] {
                press.drag(&mut dock, 0, delta);
                let mut moved = DockLayout::default();
                lay_out(&dock, bounds, &mut moved);
                assert!((moved.seats[0].height - expected).abs() < 0.001);
            }
        }
    }

    #[test]
    fn switching_keeps_edits_and_reset_only_affects_the_current_layout() {
        let mut active = LayoutPreset::Inspector;
        let mut wide = Dock::Leaf(PaneKind::Keyframes);
        let mut variants = BTreeMap::new();
        assert!(active.switch(&mut wide, &mut variants, LayoutPreset::Standard));
        wide.split_leaf(&[false], PaneKind::Speech, DockSide::Bottom);
        let edited = wide.to_saved();
        assert!(!active.switch(&mut wide, &mut variants, LayoutPreset::Standard));
        assert!(active.switch(&mut wide, &mut variants, LayoutPreset::Inspector));
        assert!(matches!(wide, Dock::Leaf(PaneKind::Keyframes)));
        assert!(active.switch(&mut wide, &mut variants, LayoutPreset::Standard));
        assert_eq!(wide.to_saved(), edited);
        wide = active.build();
        assert!(active.switch(&mut wide, &mut variants, LayoutPreset::Inspector));
        assert!(matches!(wide, Dock::Leaf(PaneKind::Keyframes)));
        assert_eq!(
            variants[&LayoutPreset::Standard],
            LayoutPreset::Standard.build().to_saved()
        );
        variants.insert(LayoutPreset::Timeline, SavedDock::Pane("unknown".into()));
        assert!(active.switch(&mut wide, &mut variants, LayoutPreset::Timeline));
        assert_eq!(wide.to_saved(), LayoutPreset::Timeline.build().to_saved());
        assert!(!variants.contains_key(&active));
    }

    #[test]
    fn a_dock_comes_back_as_it_was_saved() {
        let saved = default_dock().to_saved();
        let json = serde_json::to_string(&saved).unwrap();
        let read: SavedDock = serde_json::from_str(&json).unwrap();
        assert_eq!(Dock::from_saved(&read).unwrap().to_saved(), saved);
    }

    #[test]
    fn a_view_is_found_by_its_kind_and_taken_out_by_that_path() {
        let mut dock = default_dock();
        let path = dock.path_of(PaneKind::Inspector).unwrap();
        assert!(matches!(dock.at(&path), Dock::Leaf(PaneKind::Inspector)));
        let timeline = dock.path_of(PaneKind::Timeline).unwrap();
        dock.split_leaf(&timeline, PaneKind::Speech, DockSide::Right);
        let speech = dock.path_of(PaneKind::Speech).unwrap();
        assert!(matches!(dock.at(&speech), Dock::Leaf(PaneKind::Speech)));
        dock.remove_leaf(&speech);
        assert!(!dock.contains(PaneKind::Speech));
        assert!(dock.path_of(PaneKind::Speech).is_none());
        assert_eq!(dock.to_saved(), default_dock().to_saved());
    }

    /// The full-screen preview's layout: its one view over the whole box,
    /// no gutter to drag, and nothing at all before the box has a size.
    #[test]
    fn a_view_alone_has_the_whole_box() {
        let layout = alone(PaneKind::Preview, 1920.0, 1080.0);
        assert_eq!(layout.seats.len(), 1);
        let seat = &layout.seats[0];
        assert!(seat.kind == PaneKind::Preview);
        assert_eq!(
            (seat.index, seat.x, seat.y, seat.width, seat.height),
            (0, 0.0, 0.0, 1920.0, 1080.0)
        );
        assert!(layout.dividers.is_empty() && layout.divider_press(0).is_none());
        assert!(alone(PaneKind::Preview, 0.0, 1080.0).seats.is_empty());
    }

    #[test]
    fn a_saved_dock_that_does_not_read_is_none() {
        let unknown = SavedDock::Split {
            columns: true,
            ratio: 0.5,
            first: Box::new(SavedDock::Pane("media".into())),
            second: Box::new(SavedDock::Pane("mixer".into())),
        };
        assert!(Dock::from_saved(&unknown).is_none());
        let nan = SavedDock::Split {
            columns: true,
            ratio: f32::NAN,
            first: Box::new(SavedDock::Pane("media".into())),
            second: Box::new(SavedDock::Pane("preview".into())),
        };
        assert!(Dock::from_saved(&nan).is_none());
    }

    #[test]
    fn a_squeezed_ratio_is_pulled_back() {
        let squeezed = SavedDock::Split {
            columns: false,
            ratio: 0.0,
            first: Box::new(SavedDock::Pane("preview".into())),
            second: Box::new(SavedDock::Pane("timeline".into())),
        };
        let Some(Dock::Split { ratio, .. }) = Dock::from_saved(&squeezed) else {
            panic!("a split reads as a split");
        };
        assert!(ratio >= 0.05);
    }
}
