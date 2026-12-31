// SPDX-License-Identifier: AGPL-3.0-or-later

//! Media registration, timeline windows, and independent sound instances.

use super::*;
use concat_doc::model::{Background, MediaCut, Size, Speed, TimeMap};

struct Bin<F> {
    probe: F,
    paths: BTreeMap<String, MediaId>,
    library: BTreeMap<String, MediaId>,
}

impl<F: FnMut(&str) -> Result<Option<Media>, String>> Bin<F> {
    fn register(
        &mut self,
        doc: &mut Document<Model>,
        path: &str,
        kind: MediaKind,
        info: &Value,
        audit: &mut Audit,
    ) -> Result<MediaId, String> {
        if path.is_empty() {
            return Err("Empty local media path".into());
        }
        let key = path.replace('\\', "/");
        if let Some(id) = self.paths.get(&key) {
            return Ok(*id);
        }
        if self.paths.len() >= 4096 {
            return Err("Too many media references".into());
        }
        let name = key.rsplit('/').next().unwrap_or_default().to_string();
        let resolved = (self.probe)(path)?;
        let online = resolved.is_some();
        let media = if let Some(media) = resolved {
            media
        } else {
            audit.warn(&format!("Offline media: {name}"));
            let duration = int(&info["durationMs"]).or_else(|| int(&info["originalDuration"]));
            let dims = info.get("dimensions").unwrap_or(info);
            Media {
                name,
                path: path.to_owned(),
                length: if kind == MediaKind::Image {
                    None
                } else {
                    duration.and_then(|v| ms(v).ok()).and_then(TickLen::new)
                },
                size: Size::new(
                    num(&dims["width"], 0.) as u32,
                    num(&dims["height"], 0.) as u32,
                ),
                has_sound: kind != MediaKind::Image,
                kind,
                ..Media::default()
            }
        };
        let id = command(doc, Command::AddMedia { media })?
            .and_then(|id| id.typed())
            .ok_or("No media ID")?;
        if online {
            audit.online.insert(id);
        }
        self.paths.insert(key, id);
        Ok(id)
    }
}

fn invalid(v: &Value, field: &str) -> String {
    format!(
        "Invalid {field} for KaiPai item {} at {} ms",
        v["itemId"], v["startTime"]
    )
}

fn offset(v: &Value, parent: &Value, key: &str) -> Result<i64, String> {
    let Some(value) = parent.get(key) else {
        return Ok(0);
    };
    int(value)
        .filter(|n| ms(*n).is_ok())
        .ok_or_else(|| invalid(v, key))
}

fn speed(v: &Value) -> Result<Speed, String> {
    use concat_doc::model::{FASTEST, SLOWEST};
    if v["edit"]["isReversed"] == true || v["isFreezeFrame"] == true {
        return Err(invalid(v, "reverse or freeze"));
    }
    let Some(s) = v.get("speed") else {
        return Ok(Speed::NORMAL);
    };
    if !s.is_object() {
        return Err(invalid(v, "speed"));
    }
    if let Some(curve) = s.get("curveSpeedValues") {
        let points = curve
            .as_array()
            .filter(|p| p.len() <= 100_000)
            .ok_or_else(|| invalid(v, "speed.curveSpeedValues"))?;
        for (i, k) in points.iter().enumerate() {
            if num(k, f64::NAN) != 1.0 {
                return Err(invalid(v, &format!("speed.curveSpeedValues[{i}]")));
            }
        }
    }
    let Some(value) = s.get("value") else {
        return Ok(Speed::NORMAL);
    };
    // The editor's command intentionally clamps manual input. Reject unsupported
    // draft values before passing them to the same native rational conversion.
    let x = num(value, f64::NAN);
    if !(SLOWEST.display()..=FASTEST.display()).contains(&x) {
        return Err(invalid(v, "speed.value"));
    }
    commands::speed_from_decimal(x).ok_or_else(|| invalid(v, "speed.value"))
}

fn cut(media: MediaId, source: i64, speed: Speed) -> Result<Content, String> {
    let mut cut = MediaCut::whole(media);
    cut.time = TimeMap::Linear {
        src_in: Tick::new(ms(source)?),
        speed,
    };
    Ok(Content::Media(cut))
}

// Some split-only drafts store the full source window on *every* segment.
// Infer continuity only for an exact partition of a single, untrimmed origin.
fn partition(t: &Value, clips: &[Value]) -> Result<bool, String> {
    let original = list(t, "originalMediaItems")?;
    if clips.len() < 2 || original.len() != 1 {
        return Ok(false);
    }
    let origin = &original[0];
    let id = &origin["materialLibraryID"];
    let mut next = 0;
    if id.as_str().is_none() || int(&origin["startTime"]) != Some(0) {
        return Ok(false);
    }
    for c in clips {
        let (a, b) = span(c)?;
        let range = &c["resource"]["selectedTimeRange"];
        if a != next
            || &c["materialLibraryID"] != id
            || c["isCopy"] == true
            || c["resource"]["assetPath"] != origin["resource"]["assetPath"]
            || c["clipEnabled"] == false
            || c["isTimelineGap"] == true
            || int(&range["startMs"]) != Some(0)
            || int(&range["durationMs"]) != int(&origin["endTime"])
            || int(&c["mediaClipStartTimeMs"]) != Some(0)
            || int(&c["startTimeInsetMs"]).unwrap_or(0) != 0
            || speed(c)? != Speed::NORMAL
        {
            return Ok(false);
        }
        next = b;
    }
    Ok(Some(next) == int(&origin["endTime"])
        && Some(next) == int(&origin["resource"]["durationMs"]))
}

pub(super) fn read(
    t: &Value,
    materials: &[Value],
    doc: &mut Document<Model>,
    frame: &mut Frame,
    probe: impl FnMut(&str) -> Result<Option<Media>, String>,
    entries: &mut Vec<Placement>,
    audit: &mut Audit,
) -> Result<(), String> {
    let mut bin = Bin {
        probe,
        paths: BTreeMap::new(),
        library: BTreeMap::new(),
    };
    for f in materials {
        let id = f["id"].as_str().ok_or("Missing bin ID")?;
        let Some(path) = f["filePath"]
            .as_str()
            .filter(|p| !p.is_empty())
            .or_else(|| f["originalPath"].as_str())
        else {
            audit.warn("Library entry without a file");
            continue;
        };
        let kind = match int(&f["mediaType"]) {
            Some(1) => MediaKind::Image,
            Some(2) => MediaKind::Video,
            _ => MediaKind::Audio,
        };
        let media = bin.register(doc, path, kind, f, audit)?;
        if bin.library.insert(id.to_string(), media).is_some() {
            return Err("Duplicate library ID".into());
        }
    }
    let clips = list(t, "medias")?;
    let continuous = partition(t, clips)?;
    if continuous {
        audit.warn("Source offsets inferred from a continuous partition. Check the cuts.");
    }
    let mut fps = None;
    for c in clips {
        if c["clipEnabled"] == false || c["isTimelineGap"] == true {
            audit.record(c, "video", "disabled-or-gap")?;
            continue;
        }
        let (start, end) = span(c)?;
        let resource = &c["resource"];
        let media = if let Some(path) = resource["assetPath"].as_str().filter(|p| !p.is_empty()) {
            let kind = if int(&resource["resourceType"]) == Some(1) {
                MediaKind::Image
            } else {
                MediaKind::Video
            };
            bin.register(doc, path, kind, resource, audit)?
        } else {
            *bin.library
                .get(c["materialLibraryID"].as_str().unwrap_or_default())
                .ok_or("Unlinked video")?
        };
        let file = doc.media.get(media).ok_or("Missing media")?;
        fps = fps.or(file.rate);
        if resource
            .get("selectedTimeRange")
            .is_some_and(|range| !range.is_object())
        {
            return Err(invalid(c, "selectedTimeRange"));
        }
        let selected = offset(c, &resource["selectedTimeRange"], "startMs")?;
        let clip_in = offset(c, c, "mediaClipStartTimeMs")?;
        let inset = offset(c, c, "startTimeInsetMs")?;
        if inset != 0 || (selected != 0 && clip_in != 0 && selected != clip_in) {
            return Err(invalid(c, "conflicting source offsets"));
        }
        let source = if continuous {
            start
        } else {
            selected.max(clip_in)
        };
        if !continuous
            && start > 0
            && source == 0
            && c["isCopy"] != true
            && file.kind == MediaKind::Video
        {
            audit.warn("Zero source offset after a cut. Check for a repeated take.");
        }
        audit.budget.item()?;
        let edit = &c["edit"];
        let mut look = Look::default();
        let p = &mut look.picture;
        p.offset_x.value = num(&edit["ratioCenterX"], 0.5) - 0.5;
        let dy = num(&edit["ratioCenterY"], 0.5) - 0.5;
        p.offset_y.value = if edit["centerYFromBottom"] == true {
            -dy
        } else {
            dy
        };
        p.scale.value = num(&edit["scale"], 1.);
        p.opacity.value = num(&c["layerAlpha"], 1.).clamp(0., 1.);
        match int(&edit["canvasItem"]["canvasType"]) {
            Some(3) => {
                p.background = Some(Background::Blur { amount: 0.5 });
                audit.warn("Canvas blur approximated");
            }
            Some(4) => {
                let material = &edit["canvasItem"]["material"];
                look.canvas = int(&material["materialID"])
                    .or_else(|| int(&material["materialId"]))
                    .and_then(|id| u64::try_from(id).ok())
                    .filter(|id| *id > 0);
                if look.canvas.is_none() {
                    audit.warn("Missing canvas material ID");
                }
            }
            _ => {}
        }
        if num(&c["crop"]["cropRect"]["width"], 0.) > 0.
            || num(&edit["rotateAngle"], 0.) != 0.
            || num(&edit["flip"], 0.) != 0.
        {
            audit.warn("Custom crop, rotation or mirroring not rendered");
        }
        look.sound.volume.value = num(&c["volume"]["originVolume"], 1.).max(0.);
        look.sound.muted = c["isSplitAudio"] == true || c["volume"]["isMute"] == true;
        let rec = audit.record(c, "video", "native")?;
        audit.records[rec]["media"] = json!(media.to_string());
        audit.records[rec]["sourceInMs"] = json!(source);
        audit.records[rec]["inferred"] = json!(continuous && start > 0);
        let tr = &c["transition"];
        if tr["clipEnabled"] != false
            && tr["isEnabled"] != false
            && let Some(id) = int(&tr["material"]["materialID"])
                .or_else(|| int(&tr["material"]["materialId"]))
                .filter(|v| *v > 0)
                .or_else(|| int(&tr["subCategoryIDString"]))
                .filter(|v| *v > 0)
        {
            audit.records[rec]["transitionRef"] = json!(id.to_string());
            audit.records[rec]["transitionInferred"] = json!(
                tr["material"]["materialID"].is_null() && tr["material"]["materialId"].is_null()
            );
            audit.records[rec]["transitionDurationMs"] =
                json!(int(&c["transition"]["eatDuration"]));
        }
        entries.push(Placement {
            record: rec,
            group: Group::Video,
            layer: 0,
            start,
            end,
            content: cut(media, source, speed(c)?)?,
            look,
        });
    }
    frame.rate = fps.unwrap_or(Rate::FPS_30);
    for c in list(t, "musics")? {
        if c["clipEnabled"] == false {
            audit.record(c, "audio", "disabled")?;
            continue;
        }
        let (start, mut end) = span(c)?;
        let path = c["musicFileName"]
            .as_str()
            .filter(|p| !p.is_empty())
            .or_else(|| c["originalFileName"].as_str())
            .ok_or("Unlinked audio")?;
        let media = bin.register(doc, path, MediaKind::Audio, c, audit)?;
        let rec = audit.record(c, "audio", "native")?;
        audit.records[rec]["media"] = json!(media.to_string());
        let mut at = start;
        let mut source = offset(c, c, "musicStartTime")?;
        let looping = c["isLoop"] == true;
        let mut period = int(&c["originalDuration"]);
        if looping && let Some(length) = doc.media.get(media).and_then(|m| m.length) {
            let playable = length.dur().get() / ms(1)?;
            if period.is_some_and(|value| value > playable) {
                audit.warn("Audio loop shortened to fit the decoded source");
                audit.records[rec]["declaredPeriodMs"] = json!(period);
                period = Some(playable);
            }
        }
        if looping {
            audit.records[rec]["loopPeriodMs"] = json!(period);
        }
        let rate = speed(c)?;
        // KaiPai rounds short effects to milliseconds. Some decoded files
        // end earlier than the declared window. Don't reject the entire edit.
        if !looping
            && rate == Speed::NORMAL
            && let Some(length) = doc.media.get(media).and_then(|m| m.length)
        {
            let available = (length.dur().get() / ms(1)?).saturating_sub(source);
            if available < end - start {
                audit.warn("Audio tail truncated to fit the decoded source");
                audit.records[rec]["playableMs"] = json!(available.max(0));
                if available <= 0 {
                    audit.records[rec]["status"] = json!("outside-source");
                    continue;
                }
                end = start + available;
            }
        }
        if looping && rate != Speed::NORMAL {
            return Err(invalid(c, "loop speed"));
        }
        while at < end {
            audit.budget.item()?;
            let length = if looping {
                let available = period
                    .and_then(|n| n.checked_sub(source))
                    .filter(|n| *n > 0)
                    .ok_or("Invalid loop window")?;
                available.min(end - at)
            } else {
                end - at
            };
            let mut look = Look::default();
            let sound = &mut look.sound;
            sound.volume.value = num(&c["musicVolume"], 1.).max(0.);
            sound.muted = c["isMute"] == true;
            let fade = |k: &str| {
                TickDur::from_millis(int(&c[k]).unwrap_or(0).clamp(0, length)).ok_or("Invalid fade")
            };
            if at == start {
                sound.fade_in = fade("fadeInDuration")?;
            }
            if at + length == end {
                sound.fade_out = fade("fadeOutDuration")?;
            }
            entries.push(Placement {
                record: rec,
                group: Group::Audio,
                layer: 0,
                start: at,
                end: at + length,
                content: cut(media, source, rate)?,
                look,
            });
            at += length;
            source = 0;
        }
    }
    Ok(())
}
