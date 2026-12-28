// SPDX-License-Identifier: AGPL-3.0-or-later
//! Two independent filters around a cut, without overlapping the videos.
use super::*;
use concat_doc::model::{Key, Param};

pub(super) fn apply(entries: &mut [Placement], audit: &mut Audit) -> Result<(), String> {
    let videos: Vec<_> = entries
        .iter_mut()
        .filter(|p| p.group == Group::Video)
        .collect();
    let mut windows = vec![(0, 0); videos.len()];
    for (n, pair) in videos.windows(2).enumerate() {
        let a = &pair[0];
        let b = &pair[1];
        let rec = &mut audit.records[a.record];
        if a.end != b.start || rec["transitionRef"] != "603093539" {
            continue;
        }
        // FilterOut and FilterIn in the package. Reserve half of a very
        // short shot for the other cut, and never take media handles.
        let out_ms = 125.min((a.end - a.start) / 2);
        let in_ms = 167.min((b.end - b.start) / 2);
        if out_ms < 4 || in_ms < 4 {
            continue;
        }
        windows[n].1 = out_ms;
        windows[n + 1].0 = in_ms;
        rec["transition"] = json!({"package":"concat.gaussian-blur","atMs":a.end,
            "outMs":out_ms,"inMs":in_ms,"approximate":true});
    }
    for (p, (incoming, outgoing)) in videos.into_iter().zip(windows) {
        if incoming == 0 && outgoing == 0 {
            continue;
        }
        let mut radius = Param::fixed(Some(0.));
        let pic = &mut p.look.picture;
        let standalone = !pic.scale.is_keyed() && !pic.offset_x.is_keyed();
        // The package's Lottie snapshot uses a 156.1px Gaussian at the
        // first incoming key, with the picture entering from -0.165 of the
        // frame width and an 11 degree clockwise turn. Keep the same
        // keyframe shape in Concat's editable native parameters.
        let mut point = |t: i64, strength: f64, x: f64, rotation: f64| -> Result<(), String> {
            let at = Tick::new(ms(t)?);
            radius.keys.push(Key::linear(at, strength * 156.1));
            // Do not replace a previously reconstructed camera move.
            if standalone {
                pic.scale
                    .keys
                    .push(Key::linear(at, pic.scale.value * (1. + strength * 0.09)));
                pic.offset_x
                    .keys
                    .push(Key::linear(at, pic.offset_x.value + x));
                pic.rotation.keys.push(Key::linear(at, rotation));
            }
            Ok(())
        };
        if incoming > 0 {
            point(0, 1., -0.165, 11.)?;
            point(incoming / 3, 0.65, -0.100, 7.)?;
            point(2 * incoming / 3, 0.28, -0.040, 3.)?;
            point(incoming, 0., 0., 0.)?;
        }
        if outgoing > 0 {
            let end = p.end - p.start;
            if end - outgoing > incoming {
                point(end - outgoing, 0., 0., 0.)?;
            }
            point(end - 2 * outgoing / 3, 0.28, -0.012, -2.7)?;
            point(end - outgoing / 3, 0.65, -0.072, -5.3)?;
            point(end, 1., -0.108, -8.)?;
        }
        p.look.shake = Some(radius);
    }
    for r in &audit.records {
        if !r["transitionRef"].is_null() && r["transition"].is_null() {
            audit
                .warnings
                .insert("Unmatched transition reference kept as a hard cut".into());
        }
    }
    Ok(())
}
