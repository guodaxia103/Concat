// SPDX-License-Identifier: AGPL-3.0-or-later
//! Translate simultaneous lines together, including their entrance keys.
use super::*;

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
