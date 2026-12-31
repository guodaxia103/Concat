// SPDX-License-Identifier: AGPL-3.0-or-later
//! Two independent filters around a cut, without overlapping the videos.
use super::*;
use concat_doc::model::{Key, Param, Picture};

pub(super) fn apply(a: &mut Placement, b: &mut Placement, rec: &mut Value) -> bool {
    // FilterOut and FilterIn in the package. Reserve half of a very
    // short shot for the other cut, and never take media handles.
    let out_ms = 125.min((a.end - a.start) / 2);
    let in_ms = 167.min((b.end - b.start) / 2);
    if out_ms < 4 || in_ms < 4 {
        return false;
    }
    a.look.shake_window.1 = out_ms;
    b.look.shake_window.0 = in_ms;
    rec["transition"] = json!({"package":"concat.gaussian-blur","atMs":a.end,
            "outMs":out_ms,"inMs":in_ms,"approximate":true});
    true
}

// These are the same content-clock transforms used by a focus copy.
fn envelope(entering: bool, len: i64, end: i64) -> [(i64, f64, f64, f64); 4] {
    if entering {
        [
            (0, 1., -0.165, 11.),
            (len / 3, 0.65, -0.100, 7.),
            (2 * len / 3, 0.28, -0.040, 3.),
            (len, 0., 0., 0.),
        ]
    } else {
        [
            (end - len, 0., 0., 0.),
            (end - 2 * len / 3, 0.28, -0.012, -2.7),
            (end - len / 3, 0.65, -0.072, -5.3),
            (end, 1., -0.108, -8.),
        ]
    }
}

fn motion_key(pic: &mut Picture, at: Tick, strength: f64, x: f64, rotation: f64) {
    if pic.scale.keys.last().is_some_and(|k| k.at == at) {
        return;
    }
    pic.scale
        .keys
        .push(Key::linear(at, pic.scale.value * (1. + strength * 0.09)));
    pic.offset_x
        .keys
        .push(Key::linear(at, pic.offset_x.value + x));
    pic.rotation.keys.push(Key::linear(at, rotation));
}

// At most two four-point envelopes. Outside their windows the endpoints
// on the inner edges are the unmodified shot transform.
pub(super) fn motion(p: &Placement) -> Result<Option<Picture>, String> {
    let (incoming, outgoing) = p.look.shake_window;
    let source = &p.look.picture;
    if (incoming == 0 && outgoing == 0) || source.scale.is_keyed() || source.offset_x.is_keyed() {
        return Ok(None);
    }
    let mut pic = source.clone();
    for (entering, len) in [(true, incoming), (false, outgoing)] {
        if len > 0 {
            for (t, strength, x, rotation) in envelope(entering, len, p.end - p.start) {
                motion_key(&mut pic, Tick::new(ms(t)?), strength, x, rotation);
            }
        }
    }
    Ok(Some(pic))
}

// Split only after all matching and lane assignment. Like a native split,
// each part keeps the same source map and camera keys on the content clock.
// The blur package has no identity radius, so the middle owns no effect.
pub(in crate::kaipai) fn split_shake(
    slot: usize,
    mut p: Placement,
    planned: &mut Vec<(usize, Placement)>,
    budget: &mut Budget,
) -> Result<(), String> {
    let (incoming, outgoing) = p.look.shake_window;
    if incoming == 0 && outgoing == 0 {
        planned.push((slot, p));
        return Ok(());
    }
    let end = p.end - p.start;
    let pic = &p.look.picture;
    // Camera moves on a main clip can key these two channels.
    let camera_keys = pic.scale.keys.len() + pic.offset_y.keys.len();
    let mut start = p.start;
    for (stop, direction) in [
        (p.start + incoming, Some(true)),
        (p.end - outgoing, None),
        (p.end, Some(false)),
    ] {
        if start == stop {
            continue;
        }
        if start != p.start {
            budget.item()?;
            budget.keys(camera_keys)?;
        }
        let mut look = Look {
            picture: p.look.picture.clone(),
            sound: p.look.sound.clone(),
            cut_in: p.look.cut_in.take(),
            offset_ms: start - p.start,
            ..Default::default()
        };
        if let Some(entering) = direction {
            let len = stop - start;
            let points = envelope(entering, len, end);
            let pic = &mut look.picture;
            let standalone = !pic.scale.is_keyed() && !pic.offset_x.is_keyed();
            budget.keys(points.len() * if standalone { 4 } else { 1 })?;
            let mut radius = Param::fixed(Some(1.));
            for (t, strength, x, rotation) in points {
                let at = Tick::new(ms(t)?);
                // Preserve the package envelope within the native 1..50 px range.
                radius.keys.push(Key::linear(at, 1. + strength * 49.));
                if standalone {
                    motion_key(pic, at, strength, x, rotation);
                }
            }
            look.shake = Some(radius);
        }
        planned.push((
            slot,
            Placement {
                record: p.record,
                group: p.group,
                layer: p.layer,
                start,
                end: stop,
                content: p.content.clone(),
                look,
            },
        ));
        start = stop;
    }
    Ok(())
}
