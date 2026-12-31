// SPDX-License-Identifier: AGPL-3.0-or-later
//! Canvas packages and source-relative camera moves, independent of template ID.
use super::*;
use concat_doc::model::Key;

pub(super) fn read(
    frame: &Frame,
    doc: &mut Document<Model>,
    entries: &mut Vec<Placement>,
    audit: &mut Audit,
    asset: &mut impl FnMut(u64, &str) -> Result<Option<Media>, String>,
) -> Result<(), String> {
    let aspect = frame.width.get() as f64 / frame.height.get() as f64;
    let mut cache = BTreeMap::new();
    let mut layers = Vec::new();
    for p in entries.iter().filter(|p| p.group == Group::Video) {
        let Some(id) = p.look.canvas else { continue };
        let rec = audit.derived(p.record, p.start, p.end, "canvas", "not-rendered")?;
        audit.records[rec]["material"] = json!(id);
        audit.records[rec]["capability"] = audit.capability(id);
        if let std::collections::btree_map::Entry::Vacant(slot) = cache.entry(id) {
            let mut paths = ["mvar/res/169/169_00000.png", "mvar/res/916/916_00000.png"];
            if aspect < 1. {
                paths.swap(0, 1);
            }
            let mut media = None;
            for path in paths {
                media = asset(id, path)?.filter(|m| m.kind == MediaKind::Image && m.size.is_some());
                if media.is_some() {
                    break;
                }
            }
            slot.insert(media.map(|m| audit.register_media(doc, m)).transpose()?);
        }
        let Some(media) = cache[&id] else {
            audit.records[rec]["reason"] = json!("missing-local-texture");
            audit.warn("Missing local canvas texture");
            continue;
        };
        audit.budget.item()?;
        let size = doc
            .media
            .get(media)
            .and_then(|m| m.size)
            .ok_or("Missing canvas dimensions")?;
        let ratio = size.width.get() as f64 / size.height.get() as f64;
        let mut look = Look {
            label: Some("画布背景".into()),
            ..Default::default()
        };
        look.picture.scale.value = (ratio / aspect).max(aspect / ratio).min(10.);
        audit.records[rec]["status"] = json!("local-canvas");
        audit.records[rec]["texture"] = json!("local-first-frame");
        layers.push(Placement {
            record: rec,
            group: Group::Canvas,
            layer: 0,
            start: p.start,
            end: p.end,
            content: Content::Media(MediaCut::whole(media)),
            look,
        });
    }
    entries.extend(layers);
    Ok(())
}

// Sample in scene time, then rebase to each cut's local time. A cut inside a
// zoom or an extracted foreground must not restart the animation.
pub(super) fn motion(
    t: &Value,
    entries: &mut [Placement],
    audit: &mut Audit,
) -> Result<(), String> {
    let mut moves = Vec::new();
    for s in list(t, "scenes")? {
        if s["clipEnabled"] == false
            || !matches!(int(&s["sceneId"]), Some(604000562 | 604000600 | 604083079))
        {
            continue;
        }
        let (a, b) = span(s)?;
        let rec = audit.record(s, "scenes", "not-rendered")?;
        audit.records[rec]["material"] = s["sceneId"].clone();
        audit.records[rec]["effectID"] = s["effectID"].clone();
        audit.records[rec]["actionRange"] = s["actionRange"].clone();
        moves.push((a, b, rec, int(&s["sceneId"])));
    }
    if moves.is_empty() {
        return Ok(());
    }
    // No verified composition rule. Keep a whole scene and explicitly
    // suppress intersecting scenes. Ties never depend on source array order
    // when the resulting movement would differ.
    moves.sort_by_cached_key(|&(a, b, rec, id)| {
        let r = &audit.records[rec];
        (
            a,
            std::cmp::Reverse(int(&r["sourceLayerIndex"]).unwrap_or(0)),
            b,
            id,
            r["source"].to_string(),
        )
    });
    let mut active: Option<(i64, usize)> = None;
    moves.retain(|&(a, b, rec, _)| {
        if let Some((end, winner)) = active
            && a < end
        {
            let r = &mut audit.records[rec];
            r["status"] = json!("suppressed-overlap");
            r["overriddenBy"] = json!(winner);
            audit.warn("Overlapping camera scene skipped; check composition in the source");
            return false;
        }
        active = Some((b, rec));
        true
    });
    let mut videos: Vec<_> = entries
        .iter_mut()
        .filter(|p| matches!(p.group, Group::Video | Group::Foreground))
        .collect();
    videos.sort_by_key(|p| p.start);
    let mut live = Vec::new();
    let mut next = 0;
    for p in videos {
        // Advance only to the start. A later video can end earlier than this
        // one, so scan the remaining prefix up to this video's end separately.
        while next < moves.len() && moves[next].0 <= p.start {
            live.push(moves[next]);
            next += 1;
        }
        live.retain(|m| m.1 > p.start);
        let pic = &mut p.look.picture;
        let mut scale = BTreeMap::new();
        let mut offset = BTreeMap::new();
        for &(a, b, rec, package) in live
            .iter()
            .chain(moves[next..].iter().take_while(|m| m.0 < p.end))
        {
            Budget::take(&mut audit.budget.camera_windows, 1, "camera windows")?;
            let small = package == Some(604083079);
            let zoom = package == Some(604000562);
            let start = a.max(p.start);
            let end = b.min(p.end);
            let len = b - a;
            let ramp = (len / 3).clamp(1, 360);
            let mut points = vec![start, end];
            if a > p.start {
                points.push(a - 1);
            }
            if !small && b - start > 1 && b <= p.end {
                points.push(b - 1);
            }
            // The KaiPai scene is sampled on the render clock, rather than
            // at only eight control points. This keeps the editable curve
            // close to the source motion at 30fps and avoids visible kinks
            // when a scene crosses a media cut.
            let steps = ((len as f64 / 33.333_333).ceil() as i64).clamp(8, 240);
            for n in 0..=steps {
                points.push(a + len * n / steps);
                if small {
                    points.extend([a + ramp * n / steps, b - ramp * n / steps]);
                }
            }
            for time in points {
                if time < p.start || time > p.end || (time != a - 1 && (time < start || time > end))
                {
                    continue;
                }
                let phase = if time < a || time >= b {
                    0.
                } else if small {
                    ((time - a).min(b - time) as f64 / ramp as f64).min(1.)
                } else {
                    (time - a) as f64 / len as f64
                };
                let ease = if small {
                    phase * phase * (3. - 2. * phase)
                } else {
                    shrink(phase)
                };
                let at = ms(time - p.start)?;
                let added = usize::from(!scale.contains_key(&at))
                    + usize::from(small && !offset.contains_key(&at));
                audit.budget.keys(added)?;
                scale.insert(
                    at,
                    pic.scale.value
                        * (1.
                            + (if small {
                                -0.78
                            } else if zoom {
                                0.25
                            } else {
                                -0.15
                            }) * ease),
                );
                if small {
                    offset.insert(at, pic.offset_y.value + 0.255 * ease);
                }
            }
            if p.group == Group::Video {
                audit.budget.report()?;
                let r = &mut audit.records[rec];
                r["status"] = json!(if small {
                    "picture-window"
                } else if zoom {
                    "scale-up"
                } else {
                    "scale-down"
                });
                if !r["appliedTo"].is_array() {
                    r["appliedTo"] = json!([]);
                }
                if let Some(arr) = r["appliedTo"].as_array_mut() {
                    arr.push(json!(p.record));
                }
            }
        }
        let keys = |map: BTreeMap<i64, f64>| {
            map.into_iter()
                .map(|(t, v)| Key::linear(Tick::new(t), v))
                .collect()
        };
        if !scale.is_empty() {
            pic.scale.keys = keys(scale);
        }
        if !offset.is_empty() {
            pic.offset_y.keys = keys(offset);
        }
    }
    audit.warn(
        "Camera moves use editable scale and position curves; package borders are approximated",
    );
    Ok(())
}

// The zoom package declares a (0.66, 0, 0.34, 1) timing curve. Invert
// the horizontal component before sampling the vertical component.
fn shrink(phase: f64) -> f64 {
    if phase == 0. || phase == 1. || phase == 0.5 {
        return phase;
    }
    let (mut lo, mut hi) = (0., 1.);
    for _ in 0..20 {
        let u = (lo + hi) / 2.;
        let x = u * u * u + 3. * u * (1. - u) * (0.66 * (1. - u) + 0.34 * u);
        if x < phase {
            lo = u;
        } else {
            hi = u;
        }
    }
    let u = (lo + hi) / 2.;
    u * u * (3. - 2. * u)
}
