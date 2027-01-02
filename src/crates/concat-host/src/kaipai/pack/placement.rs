// SPDX-License-Identifier: AGPL-3.0-or-later
//! Translate simultaneous lines together, including their entrance keys.
use super::*;

/// A legacy reference may put a headline over a neighbouring text block.
/// Only fit a single static opening heading, never an animated composition.
pub(super) fn opening(r: &Recipe) -> Option<(ItemId, f64, f64)> {
    let frame = &r.doc.sequences.get(r.seq)?.frame;
    let aspect = f64::from(frame.width.get()) / f64::from(frame.height.get());
    let visible = || {
        rows(&r.doc, r.seq).filter_map(|(id, i)| {
            let Content::Title(t) = &i.content else {
                return None;
            };
            (r.doc.lanes.get(i.lane)?.visible
                && t.opacity > 0.
                && t.color.a > 0
                && !t.content.trim().is_empty()
                && i.picture.opacity != Animated::fixed(0.))
            .then_some((id, i, t))
        })
    };
    let mut headings = visible().filter(|(id, i, _)| {
        i.start == Tick::ZERO && r.roles.get(&id.to_string()).is_some_and(|k| k == "title")
    });
    let (id, item, title) = headings.next()?;
    let y = item.picture.offset_y.value;
    if headings.next().is_some() || y >= 0. || title.plate.is_some() {
        return None;
    }
    let width = |t: &Title| {
        let cols = adaptive::columns(t);
        (cols * t.font_size * 0.5
            + t.stroke_width
            + if t.plate.is_some() {
                t.plate_padding_x
            } else {
                0.
            })
            / aspect
    };
    let half = |t: &Title| t.content.lines().count() as f64 * t.line_height * 0.5;
    let w = width(title);
    let h = half(title);
    let original = y + h * title.font_size + title.stroke_width;
    let mut bottom = original;
    let end = item.end()?;
    for (other, i, t) in visible().filter(|(_, i, _)| i.start < end) {
        let p = &i.picture;
        // A later lower caption must not trigger a move. Leave the whole
        // layout untouched if a later line could occupy the upper band.
        if i.start > Tick::ZERO {
            let top = p
                .offset_y
                .keys
                .iter()
                .map(|k| k.value)
                .fold(p.offset_y.value, f64::min);
            if top < 0. {
                return None;
            }
            continue;
        }
        if p != &(Picture {
            offset_x: Animated::fixed(p.offset_x.value),
            offset_y: Animated::fixed(p.offset_y.value),
            ..Picture::default()
        }) || t.align != TextAlign::Center
            || t.max_width > 0.
            || t.max_height > 0.
        {
            return None;
        }
        if other == id || (item.picture.offset_x.value - p.offset_x.value).abs() >= w + width(t) {
            continue;
        }
        if p.offset_y.value < y {
            return None;
        }
        let top = p.offset_y.value
            - half(t) * t.font_size
            - t.stroke_width
            - if t.plate.is_some() {
                t.plate_padding_y
            } else {
                0.
            };
        if top < original {
            bottom = bottom.min(top - 0.02);
        }
    }
    // Leave 3% at the frame edge and 2% between the two blocks.
    let top = -0.47;
    let size = ((bottom - top - 2. * title.stroke_width) / (2. * h)).min(title.font_size);
    (bottom < original && size >= 0.012).then_some((
        id,
        bottom - title.stroke_width - h * size,
        size,
    ))
}

#[derive(Clone, Copy, Serialize)]
struct Anchor {
    x: f64,
    y: f64,
    zoom: f64,
}

#[derive(Clone, Copy, Serialize)]
pub(super) struct Anchors {
    speech: Anchor,
    stacked: Anchor,
}

impl Anchors {
    pub(super) fn manifest(roles: &[super::super::manifest::CaptionRole]) -> Option<Self> {
        let convert = |role: &super::super::manifest::CaptionRole| Anchor {
            x: role.anchor.x - 0.5,
            y: role.anchor.y - 0.5,
            zoom: role.scale.clamp(0.65, 1.6),
        };
        let speech = convert(roles.first()?);
        Some(Self {
            speech,
            stacked: roles.get(1).map_or(speech, convert),
        })
    }

    pub(super) fn observed(p: &Profile) -> Option<Self> {
        let main = p.primary()?;
        let convert = |r: &catalog::Role| Anchor {
            x: r.x - 0.5,
            y: r.y - 0.5,
            zoom: if r.zoom > 0. {
                r.zoom.clamp(0.65, 1.6)
            } else {
                1.
            },
        };
        let speech = convert(main);
        let stacked = p
            .roles
            .iter()
            .filter(|r| {
                !std::ptr::eq(*r, main)
                    && (0.05..=0.95).contains(&r.x)
                    && (0.05..=0.95).contains(&r.y)
                    && r.count > 1
            })
            .max_by_key(|r| (r.slot == "emphasis", r.scene, r.count, &r.stm))
            .map_or(speech, convert);
        Some(Self { speech, stacked })
    }

    // On a different take the source clock is authoritative. Use the modal
    // position from the imported captions, never the sample's timestamps.
    pub(super) fn reference(items: &[&Item]) -> Option<Self> {
        let mut positions = BTreeMap::new();
        for i in items {
            let x = i.picture.offset_x.value;
            let y = i.picture.offset_y.value;
            if (0.03..0.42).contains(&y) {
                *positions
                    .entry(((x * 100.).round() as i32, (y * 100.).round() as i32))
                    .or_insert(0usize) += 1;
            }
        }
        let ((x, y), _) = positions.into_iter().max_by_key(|(_, n)| *n)?;
        let speech = Anchor {
            x: f64::from(x) / 100.,
            y: f64::from(y) / 100.,
            zoom: 1.,
        };
        Some(Self {
            speech,
            stacked: speech,
        })
    }
}

pub(super) struct Pose {
    pub item: Item,
    pub height: f64,
    pub zoom: f64,
}

fn shift(curve: &mut Animated<f64>, delta: f64) {
    curve.value += delta;
    for key in &mut curve.keys {
        key.value += delta;
    }
}

fn delta(target: f64, a: f64, b: f64, limit: f64) -> f64 {
    if b - a > 2. * limit {
        return 0.;
    }
    (target - (a + b) * 0.5).max(-limit - a).min(limit - b)
}

/// The native lane look is the baseline. Existing offsets, keyframes and
/// locked lanes pin the composition of their entire overlapping group.
pub(super) fn movable(doc: &Model, item: &Item, locked: &HashSet<LaneId>) -> bool {
    !locked.contains(&item.lane)
        && !item.picture.offset_x.is_keyed()
        && !item.picture.offset_y.is_keyed()
        && item.picture.offset_x.value == 0.
        && doc
            .lanes
            .get(item.lane)
            .and_then(|l| l.captions.as_ref())
            .is_some_and(|look| look.offset_y == item.picture.offset_y.value)
}

pub(super) fn positions(
    cues: &[(ItemId, &Item)],
    anchors: Option<Anchors>,
    aspect: f64,
    can_move: impl Fn(&Item) -> bool,
) -> Vec<(ItemId, Pose)> {
    let mut result = Vec::with_capacity(cues.len());
    let heights = adaptive::line_limits(cues);
    let mut start = 0;
    while start < cues.len() {
        let mut stop = start + 1;
        let mut until = cues[start].1.end().unwrap_or(cues[start].1.start);
        while stop < cues.len() && cues[stop].1.start < until {
            until = until.max(cues[stop].1.end().unwrap_or(until));
            stop += 1;
        }
        let group = &cues[start..stop];
        let anchors = anchors.filter(|_| group.iter().all(|(_, i)| can_move(i)));
        let anchor = anchors.map(|a| if group.len() > 1 { a.stacked } else { a.speech });
        let bounds = |axis: fn(&Item) -> f64| {
            group
                .iter()
                .map(|(_, i)| axis(i))
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
                    (lo.min(v), hi.max(v))
                })
        };
        let (left, right) = bounds(|i| i.picture.offset_x.value);
        let (top, bottom) = bounds(|i| i.picture.offset_y.value);
        // Progressive three-line reveals share an end time. A packed
        // triangle can read out of order when narrowed. Keep the clock and
        // arrange those lines in speech order, not original screen order.
        let reveal = aspect <= 1.
            && group.len() == 3
            && bottom - top > 0.04
            && group
                .windows(2)
                .all(|p| p[0].1.start < p[1].1.start && p[0].1.end() == p[1].1.end());
        if reveal && let Some(anchor) = anchor {
            let centre_y = anchor.y.clamp(-0.315, 0.315);
            let centre_x = anchor.x.clamp(-0.10, 0.10);
            for (j, (id, i)) in group.iter().enumerate() {
                let mut item = (**i).clone();
                let step = j as f64 - 1.;
                let dx = centre_x + 0.045 * step - item.picture.offset_x.value;
                let dy = centre_y + 0.072 * step - item.picture.offset_y.value;
                shift(&mut item.picture.offset_x, dx);
                shift(&mut item.picture.offset_y, dy);
                result.push((
                    *id,
                    Pose {
                        item,
                        height: 0.043,
                        zoom: anchor.zoom,
                    },
                ));
            }
            start = stop;
            continue;
        }
        // A wide composition may have two staggered lines on either side
        // of a presenter. Compress their separation on narrower canvases,
        // only if they occupy different rows. Keep same-row words apart.
        let compact = anchors.is_some()
            && aspect <= 1.
            && bottom - top >= 0.05
            && group.len() == 2
            && right - left > 0.16;
        let half = if compact { 0.08 } else { (right - left) * 0.5 };
        let centre = (left + right) * 0.5;
        let (dx, dy, zoom) = if let Some(a) = anchor {
            // Side captions need more horizontal space on portrait canvases.
            let limit = (aspect * 0.26).clamp(0.15, 0.35);
            (
                delta(a.x, centre - half, centre + half, limit),
                delta(a.y, top, bottom, 0.39),
                a.zoom,
            )
        } else {
            (0., 0., 1.)
        };
        for (j, (id, i)) in group.iter().enumerate() {
            let mut item = (**i).clone();
            let x = item.picture.offset_x.value;
            let adjust = if compact {
                centre + (x - centre).signum() * half - x
            } else {
                0.
            };
            shift(&mut item.picture.offset_x, dx + adjust);
            shift(&mut item.picture.offset_y, dy);
            result.push((
                *id,
                Pose {
                    item,
                    height: heights[start + j],
                    zoom,
                },
            ));
        }
        start = stop;
    }
    result
}
