// SPDX-License-Identifier: AGPL-3.0-or-later

//! Read-only KaiPai desktop draft conversion. File I/O belongs to the host.
//! All positions on the source timeline are milliseconds, never frame indices.

mod capabilities;
mod media;
mod overlays;
#[cfg(test)]
mod tests;
mod text;

use concat_doc::commands::{self, Command};
use concat_doc::model::{
    Content, Frame, Item, ItemId, LaneId, Media, MediaId, MediaKind, Model, SequenceId,
};
use concat_doc::{Document, Origin, Rate, Tick, TickDur, TickLen};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Maximum draft snapshot size. Repeated source IDs in generated records
/// may copy at most one additional snapshot's worth of string data.
pub const MAX_DRAFT_BYTES: usize = 64 * 1024 * 1024;

/// A checked, independent project. No file has been written yet.
pub struct Plan {
    /// Suggested project name, before collision handling.
    pub name: String,
    /// The same frame as the document's sequence.
    pub frame: Frame,
    /// Editable items, not a flattened preview.
    pub document: Document<Model>,
    /// Audit information containing no original task responses.
    pub report: Value,
}

fn list<'a>(v: &'a Value, key: &str) -> Result<&'a [Value], String> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(&[]),
        Some(Value::Array(a)) if a.len() <= 100_000 => Ok(a),
        _ => Err(format!("Invalid or oversized {key}")),
    }
}
fn num(v: &Value, default: f64) -> f64 {
    v.as_f64()
        .or_else(|| v.as_str()?.parse().ok())
        .filter(|x| x.is_finite())
        .unwrap_or(default)
}
fn int(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_str()?.parse().ok())
}
fn ms(n: i64) -> Result<i64, String> {
    TickDur::from_millis(n)
        .filter(|_| n >= 0)
        .map(|x| x.get())
        .ok_or_else(|| format!("Invalid time: {n} ms"))
}
fn span(v: &Value) -> Result<(i64, i64), String> {
    let a = int(&v["startTime"]).ok_or("Missing startTime")?;
    let b = int(&v["endTime"]).ok_or("Missing endTime")?;
    if a < 0 || b <= a {
        return Err(format!("Invalid interval [{a},{b})"));
    }
    ms(b)?;
    Ok((a, b))
}

// Shared by all input arrays and generated layers, including report children.
struct Budget {
    media: usize,
    items: usize,
    reports: usize,
    keys: usize,
    camera_windows: usize,
    typewriter_glyphs: usize,
    text_search_bytes: usize,
    copied_id_bytes: usize,
}
impl Default for Budget {
    fn default() -> Self {
        Self {
            media: 4096,
            items: 100_000,
            reports: 400_000,
            keys: 1_000_000,
            camera_windows: 100_000,
            typewriter_glyphs: 1_000_000,
            text_search_bytes: MAX_DRAFT_BYTES,
            copied_id_bytes: MAX_DRAFT_BYTES,
        }
    }
}
impl Budget {
    fn take(left: &mut usize, n: usize, what: &str) -> Result<(), String> {
        *left = left
            .checked_sub(n)
            .ok_or_else(|| format!("Too many KaiPai {what}"))?;
        Ok(())
    }
    fn report(&mut self) -> Result<(), String> {
        Self::take(&mut self.reports, 1, "report entries")
    }
    fn item(&mut self) -> Result<(), String> {
        Self::take(&mut self.items, 1, "items")?;
        self.report() // Reserve the item link written by populate.
    }
    fn keys(&mut self, n: usize) -> Result<(), String> {
        Self::take(&mut self.keys, n, "keyframes")
    }
}

#[derive(Default)]
struct Audit {
    warnings: BTreeSet<String>,
    records: Vec<Value>,
    online: BTreeSet<MediaId>,
    paths: BTreeMap<String, MediaId>,
    budget: Budget,
}
impl Audit {
    fn register_media(
        &mut self,
        doc: &mut Document<Model>,
        media: Media,
    ) -> Result<MediaId, String> {
        let key = media.path.replace('\\', "/");
        if key.is_empty() {
            return Err("Empty local media path".into());
        }
        if let Some(id) = self.paths.get(&key) {
            return Ok(*id);
        }
        Budget::take(&mut self.budget.media, 1, "media references")?;
        let id = command(doc, Command::AddMedia { media })?
            .and_then(|id| id.typed())
            .ok_or("No media ID")?;
        self.paths.insert(key, id);
        Ok(id)
    }
    fn warn(&mut self, message: &str) {
        self.warnings.insert(message.to_owned());
    }
    fn derived(
        &mut self,
        parent: usize,
        start: i64,
        end: i64,
        kind: &str,
        status: &str,
    ) -> Result<usize, String> {
        self.budget.report()?;
        let source = &self.records[parent]["source"];
        match source {
            Value::Null | Value::Number(_) => {}
            Value::String(id) => Budget::take(
                &mut self.budget.copied_id_bytes,
                id.len(),
                "copied ID bytes",
            )?,
            _ => return Err("Invalid KaiPai itemId".into()),
        }
        let index = self.records.len();
        self.records.push(json!({
            "kind":kind, "source":source, "sourceLayerIndex":self.records[parent]["sourceLayerIndex"], "startMs":start, "endMs":end, "status":status, "items":[]
        }));
        Ok(index)
    }
    fn record(&mut self, v: &Value, kind: &str, action: &str) -> Result<usize, String> {
        self.budget.report()?;
        let index = self.records.len();
        let mut record = json!({
            "kind":kind,
            "source":v["itemId"],
            "sourceLayerIndex":int(&v["layerIndex"]),
            "startMs":v["startTime"],
            "endMs":v["endTime"],
            "status":action,
            "items":[]
        });
        if let Some(package_id) = package_id(v) {
            record["capability"] = self.capability(package_id);
        }
        self.records.push(record);
        Ok(index)
    }

    fn capability(&mut self, package_id: u64) -> Value {
        let resolution = capabilities::CapabilityRegistry::default().resolve(package_id);
        if !resolution.known {
            self.warn("Unknown package capability kept unsupported");
        }
        json!({
            "packageId": package_id,
            "kind": resolution.kind.as_str(),
            "family":capabilities::CapabilityRegistry::classify_prefix(package_id).as_str(),
            "evidence": resolution.evidence.as_str(),
            "fidelity": resolution.fidelity.as_str(),
            "fallback": resolution.fallback.as_str(),
            "handler": resolution.handler,
            "known": resolution.known,
        })
    }
}

// Preserve the original scalar (ID strings occur in desktop drafts), while
// using the first positive material ID for both execution and reporting.
fn material(v: &Value) -> &Value {
    if int(&v["materialID"]).is_some_and(|id| id > 0)
        || int(&v["materialId"]).is_none_or(|id| id <= 0)
    {
        &v["materialID"]
    } else {
        &v["materialId"]
    }
}

fn material_id(v: &Value) -> Option<u64> {
    int(material(v)).filter(|id| *id > 0).map(|id| id as u64)
}

fn package_id(v: &Value) -> Option<u64> {
    int(&v["sceneId"])
        .filter(|id| *id > 0)
        .map(|id| id as u64)
        .or_else(|| material_id(v))
        .or_else(|| {
            int(&v["subCategoryIDString"])
                .filter(|id| *id > 0)
                .map(|id| id as u64)
        })
}

// Bottom to top. Keep decorative rays below the lettering they accent.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Audio,
    Canvas,
    Video,
    // Vignettes darken the footage, including the area behind a title.
    Scene,
    BehindCaption,
    BehindTitle,
    Foreground,
    Sticker,
    Card,
    Caption,
    Title,
}

struct Placement {
    record: usize,
    group: Group,
    layer: i64,
    start: i64,
    end: i64,
    content: Content,
    look: Look,
}

#[derive(Default)]
struct Look {
    picture: concat_doc::model::Picture,
    sound: concat_doc::model::Sound,
    cut_in: Option<TickLen>,
    aperture: Option<overlays::Aperture>,
    canvas: Option<u64>,
    blur: bool,
    // Content time survives a native split at a shake window boundary.
    offset_ms: i64,
    shake_window: (i64, i64),
    shake: Option<concat_doc::model::Param>,
    label: Option<String>,
}

fn command(doc: &mut Document<Model>, cmd: Command) -> Result<Option<concat_doc::AnyId>, String> {
    let (next, result) = commands::made(doc, &cmd).map_err(|e| e.to_string())?;
    *doc = next;
    Ok(result.created)
}

fn populate(
    doc: &mut Document<Model>,
    seq: SequenceId,
    mut placements: Vec<Placement>,
    audit: &mut Audit,
) -> Result<(), String> {
    placements.sort_by_key(|p| (p.group, p.layer, p.start));
    let mut ends: Vec<i64> = Vec::new();
    let mut previous = None;
    let mut first = 0;
    let mut planned = Vec::with_capacity(placements.len());
    for p in placements {
        let group = (p.group, p.layer);
        if previous != Some(group) {
            first = ends.len();
            previous = Some(group);
        }
        let slot = (first..ends.len())
            .find(|&i| ends[i] <= p.start)
            .unwrap_or(ends.len());
        if slot == ends.len() {
            if slot >= 512 {
                return Err("Too many overlapping layers".into());
            }
            ends.push(0);
        }
        ends[slot] = p.end;
        overlays::split_shake(slot, p, &mut planned, &mut audit.budget)?;
    }
    let existing = doc.lanes.index().of(seq).count();
    for _ in existing..ends.len() {
        command(doc, Command::AddTrack { bottom: false })?;
    }
    let lanes: Vec<LaneId> = doc.lanes.index().of(seq).map(|(id, _)| id).collect();
    // Register caption lanes before adding items. Restyling populated lanes
    // would overwrite the individual positions and colours from the draft.
    let caption_slots: BTreeSet<_> = planned
        .iter()
        .filter_map(|(slot, p)| {
            matches!(p.group, Group::Caption | Group::BehindCaption).then_some(*slot)
        })
        .collect();
    for slot in caption_slots {
        command(
            doc,
            Command::SetCaptionLook {
                lane: lanes[slot],
                look: Some(Default::default()),
            },
        )?;
    }
    let mut draft = doc.begin("Import KaiPai", Origin(0));
    for (slot, p) in planned {
        let start = Tick::new(ms(p.start)?);
        let len = TickLen::new(ms(p.end - p.start)?).ok_or("Empty item")?;
        let mut item = Item::new(lanes[slot], start, len, p.content);
        item.offset = Tick::new(ms(p.look.offset_ms)?);
        item.name = match &item.content {
            Content::Media(c) => doc.media.get(c.media).ok_or("Unknown media")?.name.clone(),
            Content::Title(t) => t.content.lines().next().unwrap_or_default().to_string(),
            _ => String::new(),
        };
        item.picture = p.look.picture;
        item.sound = p.look.sound;
        if let Some(name) = p.look.label {
            item.name = name;
        }
        if let Some(len) = p.look.cut_in {
            let id = draft.mint().map_err(|_| "Too many effects")?;
            item.cut_in = Some(concat_doc::model::CutIn {
                len,
                effect: concat_doc::model::Effect::new(id, "concat.push"),
            });
        }
        if let Some(aperture) = p.look.aperture {
            let id = draft.mint().map_err(|_| "Too many masks")?;
            item.masks
                .push(concat_doc::model::Entry::Known(aperture.mask(id)));
        }
        if let Some(radius) = p.look.shake {
            use concat_doc::model::{Effect, Entry};
            let mut fx = Effect::new(
                draft.mint().map_err(|_| "Too many effects")?,
                "concat.gaussian-blur",
            );
            fx.params.insert("radius".into(), radius);
            item.effects.push(Entry::Known(fx));
        }
        if p.look.blur {
            use concat_doc::model::{Effect, Entry, Param};
            for (name, key, value) in [
                ("concat.gaussian-blur", "radius", 14.),
                ("concat.exposure", "stops", -1.35),
            ] {
                let mut fx = Effect::new(draft.mint().map_err(|_| "Too many effects")?, name);
                fx.params.insert(key.into(), Param::fixed(Some(value)));
                item.effects.push(Entry::Known(fx));
            }
        }
        let id = draft.mint::<ItemId>().map_err(|_| "Too many items")?;
        draft
            .items
            .insert(id, item)
            .map_err(|e| format!("Insert failed: {e:?}"))?;
        audit.records[p.record]["items"]
            .as_array_mut()
            .ok_or("Bad record")?
            .push(json!({"id":id.to_string(),"lane":slot,"startMs":p.start,"endMs":p.end}));
    }
    *doc = draft
        .commit()
        .map_err(|e| format!("Invalid project: {e:?}"))?
        .into_document();
    Ok(())
}

// Keep the schema boundary separate from native document construction.
// The leaf records are borrowed to avoid cloning large caption payloads.
struct DraftV2<'a> {
    timeline: &'a Value,
    materials: &'a [Value],
    name: String,
    frame: Frame,
}
impl<'a> DraftV2<'a> {
    fn read(root: &'a Value) -> Result<Self, String> {
        let t = &root["timeline"];
        if root["format"] != "actionstudio.kpfTimeline"
            || root["type"] != "kpfTimelineDraft"
            || int(&root["schemaVersion"]) != Some(2)
            || int(&t["timelineVersion"]) != Some(3)
        {
            return Err("Unsupported KaiPai draft (expected schema 2, timeline 3)".into());
        }
        let name = root
            .pointer("/app/draftName")
            .and_then(Value::as_str)
            .or_else(|| t["draftName"].as_str())
            .unwrap_or("KaiPai")
            .to_owned();
        let dim = |k: &str| -> Result<std::num::NonZeroU32, String> {
            let x = num(&t["size"][k], 0.);
            if !(1.0..=16384.0).contains(&x) {
                return Err(format!("Invalid canvas {k}"));
            }
            std::num::NonZeroU32::new((x / 2.).round() as u32 * 2).ok_or("Invalid canvas".into())
        };
        let frame = Frame {
            width: dim("width")?,
            height: dim("height")?,
            ..Frame::hd()
        };
        let materials = list(&root["app"], "projectMaterials")?;
        Ok(Self {
            timeline: t,
            materials,
            name,
            frame,
        })
    }
}

/// Convert a v2 draft. The caller supplies a local resolver for media metadata.
/// A resolver failure leaves an offline file in the bin, with a warning.
pub fn plan(root: &Value, probe: impl FnMut(&str) -> Option<Media>) -> Result<Plan, String> {
    plan_with_fonts(root, probe, |_| None)
}

/// Resolve each local font ID at most once. The host returns its real family
/// name and path. Without a package, the document keeps a system fallback.
pub fn plan_with_fonts(
    root: &Value,
    probe: impl FnMut(&str) -> Option<Media>,
    font: impl FnMut(&str) -> Option<(String, String)>,
) -> Result<Plan, String> {
    plan_with_assets(root, probe, font, |_, _| None)
}

/// Resolve known local asset frames by package ID and fixed relative filename.
pub fn plan_with_assets(
    root: &Value,
    probe: impl FnMut(&str) -> Option<Media>,
    font: impl FnMut(&str) -> Option<(String, String)>,
    asset: impl FnMut(u64, &str) -> Option<String>,
) -> Result<Plan, String> {
    plan_with_resources(root, probe, font, asset, &mut ())
}

/// Layout metadata from a local text package, in its design units.
#[derive(Clone, Copy, Debug)]
pub struct LineMetric {
    /// Reference font size.
    pub size: f64,
    /// Centre of the editable rectangle.
    pub center: [f64; 2],
}

/// Optional host services. Pure conversion and offline drafts can omit both.
pub trait Resources {
    /// Resolve a known local text package, without running its scripts.
    fn lines(&mut self, _id: u64) -> Vec<LineMetric> {
        Vec::new()
    }
    /// Samples as (relative ms, normalised x, normalised y) in the source frame.
    fn track(&mut self, _media: &Media, _from: i64, _len: i64) -> Vec<(i64, f64, f64)> {
        Vec::new()
    }
}
impl Resources for () {}

/// Convert a draft using optional local geometry and tracking.
pub fn plan_with_resources(
    root: &Value,
    mut probe: impl FnMut(&str) -> Option<Media>,
    font: impl FnMut(&str) -> Option<(String, String)>,
    asset: impl FnMut(u64, &str) -> Option<String>,
    local: &mut dyn Resources,
) -> Result<Plan, String> {
    plan_checked(root, |path| Ok(probe(path)), font, asset, local)
}

/// Convert a draft with a fallible resolver. Refused paths abort immediately.
/// Only successfully probed videos can reach the optional tracker.
pub fn plan_checked(
    root: &Value,
    probe: impl FnMut(&str) -> Result<Option<Media>, String>,
    font: impl FnMut(&str) -> Option<(String, String)>,
    asset: impl FnMut(u64, &str) -> Option<String>,
    local: &mut dyn Resources,
) -> Result<Plan, String> {
    plan_with_budget(root, probe, font, asset, local, Budget::default())
}

fn plan_with_budget(
    root: &Value,
    mut probe: impl FnMut(&str) -> Result<Option<Media>, String>,
    mut font: impl FnMut(&str) -> Option<(String, String)>,
    mut asset: impl FnMut(u64, &str) -> Option<String>,
    local: &mut dyn Resources,
    budget: Budget,
) -> Result<Plan, String> {
    let DraftV2 {
        timeline: t,
        materials,
        name,
        mut frame,
    } = DraftV2::read(root)?;
    let mut audit = Audit {
        budget,
        ..Default::default()
    };
    let mut doc = Document::<Model>::new();
    let seq: SequenceId = command(&mut doc, Command::AddTimeline)?
        .and_then(|id| id.typed())
        .ok_or("Missing sequence")?;
    command(&mut doc, Command::SelectTimeline { sequence: seq })?;
    let mut entries = Vec::new();
    media::read(
        t,
        materials,
        &mut doc,
        &mut frame,
        &mut probe,
        &mut entries,
        &mut audit,
    )?;
    command(
        &mut doc,
        Command::SetTimelineVideo {
            sequence: seq,
            frame: frame.clone(),
        },
    )?;
    let families = text::fonts(t, &mut doc, &mut font, &mut audit)?;
    text::read(t, &frame, &mut entries, &mut audit, &families, local)?;
    overlays::read(
        t,
        &frame,
        &mut doc,
        &mut entries,
        &mut audit,
        &mut |id, path| match asset(id, path) {
            Some(file) => probe(&file),
            None => Ok(None),
        },
        local,
    )?;
    for key in [
        "pips",
        "imageMattingPips",
        "arStickers",
        "mosaics",
        "replaceMusics",
    ] {
        for v in list(t, key)? {
            let id = audit.record(v, key, "not-rendered")?;
            audit.records[id]["material"] = json!(v.get("sceneId").or(v.get("materialID")));
            audit.warn(&format!("Not rendered: {key}"));
        }
    }
    if entries.is_empty() {
        return Err("No supported visible or audible items".into());
    }
    let duration = entries.iter().map(|p| p.end).max().unwrap_or_default();
    populate(&mut doc, seq, entries, &mut audit)?;
    let mut report = json!({"version":4,"schema":2,"timeline":3,"sourceCanvas":t["size"],"durationMs":duration,"fonts":families,
        "frame":{"width":frame.width.get(),"height":frame.height.get(),"rateNum":frame.rate.num(),"rateDen":frame.rate.den()},
        "mediaCount":doc.media.len(),"itemCount":doc.items.len(),"laneCount":doc.lanes.len(),
        "warnings":audit.warnings});
    report["objects"] = Value::Array(audit.records);
    Ok(Plan {
        name,
        frame,
        document: doc,
        report,
    })
}
