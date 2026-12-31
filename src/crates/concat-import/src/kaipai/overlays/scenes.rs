// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;
use concat_doc::model::{Animated, Color, Key, Mask, MaskId, MaskShape, MaskSource, ShapeStyle};

pub(in crate::kaipai) struct Aperture {
    x: f64,
    y: f64,
    diameter: f64,
    soft: bool,
    track: Vec<(Tick, f64, f64)>,
    bottom: Option<f64>,
}

impl Aperture {
    pub(in crate::kaipai) fn mask(self, id: MaskId) -> Mask {
        let mut mask = Mask::circle(id);
        mask.invert = true;
        mask.x.value = self.x;
        mask.y.value = self.y;
        for (at, x, y) in self.track {
            mask.x.keys.push(Key::linear(at, x + self.x));
            mask.y.keys.push(Key::linear(at, y + self.y));
        }
        if let Some(feather) = self.bottom {
            mask.invert = false;
            mask.feather.value = feather;
            mask.source = MaskSource::Shape {
                shape: MaskShape::Rectangle,
                width: Animated::fixed(4.),
                height: Animated::fixed(1.),
                roundness: Animated::fixed(0.),
            };
            return mask;
        }
        mask.feather.value = if self.soft { 0.48 } else { 0.035 };
        mask.source = MaskSource::Shape {
            shape: MaskShape::Circle,
            width: Animated::fixed(self.diameter),
            height: Animated::fixed(self.diameter),
            roundness: Animated::fixed(0.),
        };
        mask
    }
}

fn slider(s: &Value, key: &str, default: f64) -> f64 {
    s["paramConfig"]["sliderModels"]
        .as_array()
        .and_then(|v| v.iter().find(|p| p["identifier"] == key))
        .map(|p| num(&p["value"], default).clamp(0., 1.))
        .unwrap_or(default)
}

pub(super) fn read(
    t: &Value,
    frame: &Frame,
    doc: &mut Document<Model>,
    entries: &mut Vec<Placement>,
    audit: &mut Audit,
    asset: &mut impl FnMut(u64, &str) -> Result<Option<Media>, String>,
    local: &mut dyn Resources,
) -> Result<(), String> {
    let aspect = frame.width.get() as f64 / frame.height.get() as f64;
    let mut cache = BTreeMap::new();
    for s in list(t, "scenes")? {
        if s["clipEnabled"] != false
            && matches!(int(&s["sceneId"]), Some(604000562 | 604000600 | 604083079))
        {
            continue;
        }
        let rec = audit.record(s, "scenes", "not-rendered")?;
        audit.records[rec]["material"] = s["sceneId"].clone();
        if s["clipEnabled"] == false {
            audit.records[rec]["status"] = json!("disabled");
            continue;
        }
        if int(&s["sceneId"]) == Some(604049527) {
            let (start, end) = span(s)?;
            audit.budget.item()?;
            let mut look = Look {
                label: Some("底部压暗".into()),
                ..Default::default()
            };
            let depth = slider(s, "slider1", 0.12);
            look.picture.opacity.value = slider(s, "slider3", 0.88);
            look.aperture = Some(Aperture {
                x: 0.,
                y: 0.5 + aspect.min(1.) * 0.5 - depth,
                diameter: 1.,
                soft: true,
                track: vec![],
                bottom: Some(slider(s, "slider2", 0.38)),
            });
            let shape = ShapeStyle {
                width: aspect,
                height: 1.,
                fill: Some(Color::BLACK),
                ..Default::default()
            };
            entries.push(Placement {
                record: rec,
                group: Group::Scene,
                layer: int(&s["layerIndex"]).unwrap_or(0),
                start,
                end,
                content: Content::Shape(shape),
                look,
            });
            audit.records[rec]["status"] = json!("bottom-shade");
            continue;
        }
        let soft = match int(&s["sceneId"]) {
            Some(604000528) => true,
            Some(604000627) => false,
            _ => {
                audit.warn("Unsupported scene");
                continue;
            }
        };
        let (start, end) = span(s)?;
        audit.budget.item()?;
        let (source_aspect, scale, dx, dy) = entries
            .iter()
            .find(|p| p.group == Group::Video && p.start <= start && start < p.end)
            .and_then(|p| {
                let Content::Media(c) = &p.content else {
                    return None;
                };
                let size = doc.media.get(c.media)?.size?;
                Some((
                    size.width.get() as f64 / size.height.get() as f64,
                    p.look.picture.scale.value,
                    p.look.picture.offset_x.value,
                    p.look.picture.offset_y.value,
                ))
            })
            .unwrap_or((aspect, 1., 0., 0.));
        let mut look = Look {
            label: Some(if soft { "焦点" } else { "聚焦框" }.into()),
            ..Default::default()
        };
        look.picture.offset_x.value = dx;
        look.picture.offset_y.value = dy;
        let mut image = None;
        if soft {
            let path = if source_aspect < 1. {
                "ar/res/template/arp/s/s_00000.png"
            } else {
                "ar/res/template/arp/h/h_00000.png"
            };
            if !cache.contains_key(path) {
                let id = asset(604000528, path)?
                    .filter(|m| m.kind == MediaKind::Image)
                    .map(|m| still(doc, m))
                    .transpose()?;
                cache.insert(path, id);
            }
            image = cache[path];
        }
        let content = if let Some(id) = image {
            // This is a matte over the fitted source, not over the blurred
            // extension. Match the source aspect even for a non-16:9 file.
            let tex = doc
                .media
                .get(id)
                .and_then(|m| m.size)
                .map(|sz| sz.width.get() as f64 / sz.height.get() as f64)
                .unwrap_or(source_aspect);
            look.picture.scale.value =
                scale * (aspect / source_aspect).min(1.) / (aspect / tex).min(1.);
            look.picture.stretch_x.value = source_aspect / tex;
            // A fixed matte would stay in the centre while the two pictures
            // slide underneath it. Fade it out over the outgoing half.
            if let Some((at, half)) = entries.iter().find_map(|p| {
                let half = p.look.cut_in?.get() / ms(2).ok()?;
                (start < p.start && p.start <= end && end - p.start <= half)
                    .then_some((p.start - start, half))
            }) {
                audit.budget.keys(2)?;
                look.picture.opacity.keys = vec![
                    Key::linear(Tick::new(ms((at - half).max(0))?), 1.),
                    Key::linear(Tick::new(ms(at)?), 0.),
                ];
            }
            audit.records[rec]["status"] = json!("local-focus-matte");
            audit.warn("Focus uses a representative local matte, not all texture frames");
            Content::Media(MediaCut::whole(id))
        } else {
            if soft {
                audit.warn("Focus matte missing; using a soft native mask")
            }
            let shape = ShapeStyle {
                width: source_aspect.min(aspect),
                height: (aspect / source_aspect).min(1.),
                fill: Some(Color::BLACK),
                ..Default::default()
            };
            look.picture.scale.value = scale;
            look.aperture = Some(Aperture {
                x: slider(s, "slider2", 0.5) - 0.5,
                y: slider(s, "slider3", 0.5) - 0.5,
                diameter: slider(s, "slider1", 0.75).max(0.05),
                soft,
                track: Vec::new(),
                bottom: None,
            });
            let opacity = if soft { 0.52 } else { 0.85 };
            look.picture.opacity.value = opacity;
            let ramp = (end - start).min(450) / 3;
            if ramp > 0 {
                audit.budget.keys(4)?;
                look.picture.opacity.keys = vec![
                    Key::linear(Tick::ZERO, 0.),
                    Key::linear(Tick::new(ms(ramp)?), opacity),
                    Key::linear(Tick::new(ms(end - start - ramp)?), opacity),
                    Key::linear(Tick::new(ms(end - start)?), 0.),
                ];
            }
            let matched = entries
                .iter()
                .find(|p| p.group == Group::Video && p.start <= start && end <= p.end);
            let mut result = Content::Shape(shape);
            audit.records[rec]["status"] = json!("native-aperture");
            if !soft
                && let Some(p) = matched
                && let Content::Media(cut) = &p.content
                && audit.online.contains(&cut.media)
                && let Some(file) = doc.media.get(cut.media)
                && file.kind == MediaKind::Video
                && file.size.is_some()
                && let TimeMap::Linear { src_in, speed } = cut.time
                && speed == Speed::NORMAL
            {
                let from = src_in.get() / ms(1)? + start - p.start;
                let mut clone = cut.clone();
                clone.time = TimeMap::Linear {
                    src_in: Tick::new(ms(from)?),
                    speed,
                };
                result = Content::Media(clone);
                look.sound.muted = true;
                look.blur = true;
                if let Some(mask) = &mut look.aperture {
                    for (dt, x, y) in local.track(file, from, end - start) {
                        if dt >= 0 && dt < end - start && x.is_finite() && y.is_finite() {
                            let at = Tick::new(ms(dt)?);
                            if mask.track.last().is_none_or(|k| k.0 < at) {
                                audit.budget.keys(2)?;
                                mask.track
                                    .push((at, x.clamp(0., 1.) - 0.5, y.clamp(0., 1.) - 0.5));
                            }
                        }
                    }
                    audit.records[rec]["faceSamples"] = json!(mask.track.len());
                    if mask.track.is_empty() {
                        audit.warn("No reliable face; blur uses saved centre");
                    }
                    audit.records[rec]["status"] = json!("masked-blur");
                }
            } else if !soft {
                audit.warn("No single normal-speed source for focus; using a static aperture");
            }
            result
        };
        entries.push(Placement {
            record: rec,
            group: Group::Scene,
            layer: int(&s["layerIndex"]).unwrap_or(0),
            start,
            end,
            content,
            look,
        });
    }
    Ok(())
}
