// SPDX-License-Identifier: AGPL-3.0-or-later
//! Editable local packaging. The source and each result are separate native
//! sequences. Only the binding is extra data; older editors can edit the result.
use concat_doc::{Document, Draft, Origin, Tick, TickDur, model::*};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

mod adaptive;
mod catalog;
mod placement;
mod report;
pub(super) use report::bind_project;
mod signature;
use super::manifest::Manifest;
pub use adaptive::fitted_captions;
pub use catalog::{Palette, Profile};
#[cfg(test)]
mod tests;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const FIELD: &str = "concat_kaipai_pack_v1";
/// Template id, display name and local import directory.
pub const STYLES: [(&str, &str, &str); 6] = [
    ("SEC0078", "轻透雅粉", "P4 · 轻透雅粉"),
    ("SEC0085", "醒神蓝白", "P4 · 醒神蓝白"),
    ("SEC0134", "专业绿", "P4 · 专业绿 AI 画中画"),
    ("SEC0129", "极简绿", "P4 · 原稿 SEC0129"),
    ("SEC0140", "漫味粗标", "P4 · 网感模板 SEC0140"),
    ("SEC0054", "高级红·双语", "P7 · SEC0054"),
];
#[derive(Serialize, Deserialize, PartialEq)]
struct Binding {
    source: String,
    style: String,
    version: String,
}
fn binding(seq: &Sequence) -> Option<Binding> {
    let (_, raw) = seq.residual.fields.iter().find(|(key, _)| key == FIELD)?;
    serde_json::from_str(&raw.0).ok()
}
fn origin(doc: &Model) -> Option<SequenceId> {
    let current = doc.view.showing?;
    let Some(key) = binding(doc.sequences.get(current)?) else {
        return Some(current);
    };
    doc.sequences.ids().find(|id| id.to_string() == key.source)
}

fn rows(doc: &Model, seq: SequenceId) -> impl Iterator<Item = (ItemId, &Item)> {
    doc.lanes.index().of(seq).flat_map(move |(lane, _)| {
        doc.items
            .index()
            .on_lane(lane)
            .filter_map(move |(id, _, _)| doc.items.get(id).map(|i| (id, i.as_ref())))
    })
}

/// The application can switch tabs without reading a template from disk.
pub enum Plan {
    /// An existing version or the original.
    Select(SequenceId),
    /// A new editable sequence prepared off the source, pending validation.
    Create(Box<Draft<Model>>, bool, usize),
    /// Need the editor's normal speech recognition or subtitle import.
    Captions,
}

struct Recipe {
    doc: Document<Model>,
    seq: SequenceId,
    roles: BTreeMap<String, String>,
    manifest: Option<Manifest>,
    accent: Option<Color>,
    anchors: Option<placement::Anchors>,
    camera_peaks: Vec<f64>,
    highlights: Option<usize>,
}
fn local(root: &Path, name: &str) -> Result<PathBuf> {
    let path = root.join(name);
    let meta = fs::symlink_metadata(&path)?;
    if !meta.is_file() || meta.len() > 32 * 1024 * 1024 {
        return Err("Invalid local template".into());
    }
    Ok(path)
}
impl Recipe {
    fn load(root: &Path, style: usize) -> Result<Self> {
        let (code, _, folder) = STYLES[style];
        Self::read(root, &root.join(folder), code)
    }

    fn read(root: &Path, path: &Path, code: &str) -> Result<Self> {
        let path = path.canonicalize()?;
        if !path.starts_with(root.canonicalize()?) {
            return Err("Invalid template directory".into());
        }
        let report: serde_json::Value =
            serde_json::from_slice(&fs::read(local(&path, "kaipai-import.json")?)?)?;
        if report["template"] != code {
            return Err("Wrong template".into());
        }
        let project = fs::read(local(&path, "project.concat")?)?;
        let doc = concat_doc::file::read(&project)
            .map_err(|e| e.to_string())?
            .document;
        let seq = doc.view.showing.ok_or("Missing timeline")?;
        let roles = report::roles(&report, &project, &doc, seq)?;
        let manifest = match fs::symlink_metadata(path.join("kaipai-manifest.json")) {
            Ok(_) => Some(Manifest::parse(&fs::read(local(
                &path,
                "kaipai-manifest.json",
            )?)?)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        if let Some(m) = &manifest {
            let frame = &doc.sequences.get(seq).ok_or("Missing reference")?.frame;
            if m.template.code != code
                || (!m.source_sequence.is_empty() && m.source_sequence != seq.to_string())
                || m.canvas.width != frame.width.get()
                || m.canvas.height != frame.height.get()
            {
                return Err("Manifest does not describe this template".into());
            }
        }
        Ok(Self {
            doc,
            seq,
            roles,
            manifest,
            accent: None,
            anchors: None,
            camera_peaks: report::camera_peaks(&report),
            highlights: None,
        })
    }

    fn matches(&self, doc: &Model, seq: SequenceId) -> bool {
        let Some(base) = doc.sequences.get(seq) else {
            return false;
        };
        if self
            .doc
            .sequences
            .get(self.seq)
            .is_none_or(|r| r.frame != base.frame)
        {
            return false;
        }
        // A pristine imported timeline or a single unmodified full-length source.
        if self.manifest.as_ref().is_some_and(|m| !m.can_copy()) {
            return false;
        }
        if seq == self.seq
            && self
                .doc
                .sequences
                .get(self.seq)
                .is_some_and(|r| r.as_ref() == base.as_ref())
            && rows(doc, seq).eq(rows(&self.doc, self.seq))
            && doc
                .lanes
                .index()
                .of(seq)
                .all(|(l, _)| doc.lanes.get(l) == self.doc.lanes.get(l))
            && rows(doc, seq)
                .flat_map(|(_, i)| i.media())
                .all(|m| doc.media.get(m) == self.doc.media.get(m))
        {
            return true;
        }
        let mut clips = rows(doc, seq);
        let Some((_, clip)) = clips.next() else {
            return false;
        };
        let Content::Media(cut) = &clip.content else {
            return false;
        };
        if clips.next().is_some()
            || clip.start != Tick::ZERO
            || clip.offset != Tick::ZERO
            || *cut != MediaCut::whole(cut.media)
            || clip.picture != Picture::default()
            || clip.sound != Sound::default()
            || !clip.nested_ids().is_empty()
            || !clip.unheard.is_empty()
            || clip.link.is_some()
            || doc
                .lanes
                .get(clip.lane)
                .is_none_or(|l| l.muted || !l.visible)
        {
            return false;
        }
        let Some(m) = doc.media.get(cut.media) else {
            return false;
        };
        if m.kind != MediaKind::Video
            || m.placeholder
            || m.path.is_empty()
            || m.size.is_none()
            || m.length != Some(clip.len)
        {
            return false;
        }
        // The target's entire main track must partition this take, in order,
        // without gaps, repeats, trims or speed changes. Additional video
        // layers may only sample the same take at the same source time.
        let mut intervals = Vec::new();
        for (id, item) in rows(&self.doc, self.seq) {
            let primary = self
                .roles
                .get(&id.to_string())
                .is_some_and(|r| r == "video");
            let Content::Media(v) = &item.content else {
                if primary {
                    return false;
                }
                continue;
            };
            let Some(src) = self.doc.media.get(v.media) else {
                return false;
            };
            if !primary && src.kind != MediaKind::Video {
                continue;
            }
            let Some(end) = item.end() else {
                return false;
            };
            if src.kind != MediaKind::Video
                || src.placeholder
                || src.path != m.path
                || src.length != m.length
                || src.size != m.size
                || src.rate != m.rate
                || v.take != Take::Whole
                || v.stream.is_some()
                || v.enhanced.is_some()
                || !matches!(
                    v.time,
                    TimeMap::Linear {
                        speed: Speed::NORMAL,
                        ..
                    }
                )
                || v.time.source_at(item.offset) != Some(item.start)
                || end > Tick::ZERO + clip.len.dur()
            {
                return false;
            }
            if primary {
                intervals.push((item.start, end));
            }
        }
        intervals.sort_unstable();
        let mut next = Tick::ZERO;
        for (begin, end) in intervals {
            if begin != next {
                return false;
            }
            next = end;
        }
        covers_take(next, clip.len)
    }
}

// Imported timeline endpoints have millisecond resolution, while the probed
// file can end between milliseconds. Only the last endpoint can be truncated.
fn covers_take(end: Tick, length: concat_doc::TickLen) -> bool {
    let ticks = length.get();
    let per_ms = concat_doc::TICKS_PER_SECOND / 1000;
    end.get() == ticks || (end > Tick::ZERO && end.get() == ticks - ticks % per_ms)
}

fn readable(path: &Path) -> bool {
    path.is_absolute()
        && !path.to_string_lossy().starts_with(r"\\")
        && !path.to_string_lossy().starts_with("//")
        && fs::File::open(path)
            .and_then(|f| f.metadata())
            .is_ok_and(|m| m.is_file() && m.len() > 0)
}

// The installed cache and a private mirror can store identical faces at
// different paths. Compare bytes only for same-family, same-size candidates.
fn same_font_file(a: &Path, b: &Path) -> std::io::Result<bool> {
    use std::io::Read;
    if a == b || a.canonicalize()? == b.canonicalize()? {
        return Ok(true);
    }
    let (mut a, mut b) = (fs::File::open(a)?, fs::File::open(b)?);
    let mut remaining = a.metadata()?.len();
    if remaining != b.metadata()?.len() || remaining > 64 * 1024 * 1024 {
        return Ok(false);
    }
    let (mut x, mut y) = ([0; 16384], [0; 16384]);
    while remaining > 0 {
        let n = remaining.min(x.len() as u64) as usize;
        a.read_exact(&mut x[..n])?;
        b.read_exact(&mut y[..n])?;
        if x[..n] != y[..n] {
            return Ok(false);
        }
        remaining -= n as u64;
    }
    Ok(true)
}

/// Native AddFont deduplicates by path. A family may contain several weights.
/// Reuse identical faces without registering the mirror twice. A distinct face
/// must resolve inside the trusted package roots, never replace the source.
pub fn font_source(font: &Font, installed: &[Font]) -> Option<PathBuf> {
    if installed.iter().any(|f| f == font) && readable(Path::new(&font.path)) {
        return Some(font.path.clone().into());
    }
    let path = super::material(&font.path, "Fonts").filter(|p| readable(p))?;
    let mut same_family = false;
    for f in installed {
        let existing = Path::new(&f.path);
        if f.family != font.family {
            if existing == path {
                return None;
            }
            continue;
        }
        same_family = true;
        if readable(existing) && same_font_file(existing, &path).unwrap_or(false) {
            return Some(existing.to_owned());
        }
    }
    if same_family
        && (path.metadata().ok()?.len() > 64 * 1024 * 1024
            || !concat_text::families_in(&path).contains(&font.family))
    {
        return None;
    }
    Some(path)
}

fn asset(draft: &mut Draft<Model>, asset: &Media) -> Result<MediaId> {
    let matching = |path: &Path| {
        draft
            .media
            .iter()
            .find(|(_, m)| {
                Path::new(&m.path) == path
                    && !m.placeholder
                    && m.kind == asset.kind
                    && m.size == asset.size
                    && m.rate == asset.rate
                    && m.length == asset.length
            })
            .map(|(id, _)| id)
    };
    let original = Path::new(&asset.path);
    let in_bin = matching(original);
    if let Some(id) = in_bin
        && readable(original)
    {
        return Ok(id);
    }
    if asset.kind == MediaKind::Video {
        // Never redirect the user's take to an unrelated file. Keep the
        // existing offline reference and report it on the resulting plan.
        return in_bin.ok_or_else(|| "Unavailable media".into());
    }
    let path = super::material(&asset.path, "Packages")
        .filter(|p| readable(p))
        .ok_or("Missing package")?;
    if let Some(id) = matching(&path) {
        return Ok(id);
    }
    if draft.media.iter().any(|(_, m)| Path::new(&m.path) == path) {
        return Err("Package media metadata conflict".into());
    }
    let mut asset = asset.clone();
    asset.path = path.to_string_lossy().into_owned();
    asset.folder = None;
    let id = draft.mint()?;
    draft.media.insert(id, asset)?;
    Ok(id)
}

fn offline_media(doc: &Model, seq: SequenceId) -> usize {
    let media = rows(doc, seq)
        .flat_map(|(_, item)| item.media())
        .chain(doc.sequences.get(seq).and_then(|s| s.background.media()))
        .collect::<HashSet<_>>();
    media
        .iter()
        .filter(|&&id| {
            doc.media
                .get(id)
                .is_none_or(|m| m.placeholder || !readable(Path::new(&m.path)))
        })
        .count()
}

/// Audio belonging to the imported layout ends at the last picture, unless
/// the manifest explicitly marks this interval as an intentional tail.
fn audio_limits(recipe: &Recipe) -> BTreeMap<ItemId, Tick> {
    let role = |id: ItemId| recipe.roles.get(&id.to_string()).map(String::as_str);
    let mut limits = BTreeMap::new();
    if let Some(end) = rows(&recipe.doc, recipe.seq)
        .filter(|(id, _)| role(*id) == Some("video"))
        .filter_map(|(_, i)| i.end())
        .max()
    {
        for (id, item) in rows(&recipe.doc, recipe.seq) {
            if role(id) != Some("audio") || item.end().is_none_or(|stop| stop <= end) {
                continue;
            }
            let tail = recipe.manifest.as_ref().is_some_and(|m| {
                m.audio.iter().any(|audio| {
                    audio.kind == "tail"
                        && TickDur::from_millis(audio.start_ms).map(|d| Tick::ZERO + d)
                            == Some(item.start)
                        && TickDur::from_millis(audio.end_ms).map(|d| Tick::ZERO + d) == item.end()
                })
            });
            if !tail {
                limits.insert(id, end);
            }
        }
    }
    limits
}

fn copy_layers(
    draft: &mut Draft<Model>,
    doc: &Model,
    from: SequenceId,
    to: SequenceId,
    template: Option<&Recipe>,
) -> Result<BTreeMap<ItemId, ItemId>> {
    let mut lanes = BTreeMap::new();
    for (id, _) in doc.lanes.index().of(from) {
        let mut lane = doc.lanes.get(id).ok_or("Missing lane")?.as_ref().clone();
        lane.sequence = to;
        let new = draft.mint()?;
        draft.lanes.insert(new, lane)?;
        lanes.insert(id, new);
    }
    let limits = template.map(audio_limits).unwrap_or_default();
    let mut ids = BTreeMap::new();
    for (id, item) in rows(doc, from) {
        if limits.get(&id).is_none_or(|&end| item.start < end) {
            ids.insert(id, draft.mint()?);
        }
    }
    let remap = |item: &Item, draft: &mut Draft<Model>| -> Result<Item> {
        let mut next = item.with_new_ids(draft)?;
        next.lane = *lanes.get(&item.lane).ok_or("Missing caption lane")?;
        next.link = next.link.take().and_then(|mut link| {
            link.to = *ids.get(&link.to)?;
            Some(link)
        });
        next.heard = item.heard.and_then(|mut heard| {
            heard.clip = *ids.get(&heard.clip)?;
            Some(heard)
        });
        Ok(next)
    };
    for (id, item) in rows(doc, from) {
        let Some(&new) = ids.get(&id) else { continue };
        let mut next = remap(item, draft)?;
        for hidden in &item.unheard {
            next.unheard.push(remap(hidden, draft)?);
        }
        if let Some(&end) = limits.get(&id) {
            next.len = (end - next.start)
                .to_len()
                .ok_or("Invalid sound duration")?;
        }
        if template.is_some() {
            if let Content::Media(cut) = &mut next.content {
                if cut.enhanced.is_some() || item.media().any(|m| m != cut.media) {
                    return Err("Unsupported template media".into());
                }
                cut.media = asset(draft, doc.media.get(cut.media).ok_or("Missing media")?)?;
            } else if !matches!(next.content, Content::Title(_) | Content::Shape(_)) {
                return Err("Unsupported template item".into());
            }
        }
        draft.items.insert(new, next)?;
    }
    Ok(ids)
}

/// A rising caption may start inside the lower line of a stacked pair.
/// Keep the final anchor, fade and timing. Only shorten the approach from below.
fn entrance_limit(r: &Recipe, id: ItemId, item: &Item) -> Option<f64> {
    let is_caption = |k: ItemId| r.roles.get(&k.to_string()).is_some_and(|v| v == "caption");
    let Content::Title(t) = &item.content else {
        return None;
    };
    let y = &item.picture.offset_y;
    if !is_caption(id)
        || y.keys.len() != 2
        || y.keys[0].at != Tick::ZERO
        || y.keys[0].value <= y.value
        || y.keys[1].value != y.value
    {
        return None;
    }
    let mut limit = y.keys[0].value;
    for (other, line) in rows(&r.doc, r.seq) {
        let Content::Title(below) = &line.content else {
            continue;
        };
        if !is_caption(other)
            || line.start > item.start
            || line.end()? <= item.start
            || line.picture.offset_y.value <= y.value
            || (item.picture.offset_x.value - line.picture.offset_x.value).abs() > 0.2
        {
            continue;
        }
        // Half an em per line, plus room for the outline and shadow.
        let space = (t.font_size + below.font_size) * 0.5 + 0.012;
        limit = limit.min((line.picture.offset_y.value - space).max(y.value));
    }
    (limit < y.keys[0].value).then_some(limit)
}

/// Build one version, reusing the existing one if the original is unchanged.
/// None switches to the source timeline. No writes occur before session commit.
pub fn plan(
    doc: &Document<Model>,
    root: &Path,
    style: Option<usize>,
    locked: &HashSet<LaneId>,
) -> Result<Plan> {
    let Some(style) = style else {
        return Ok(Plan::Select(
            origin(doc).ok_or("Missing original timeline")?,
        ));
    };
    build(doc, root, style, None, locked)
}

/// A profile needs a text sample for inference, but none is installed.
#[derive(Debug)]
pub struct MissingPresets;

impl std::fmt::Display for MissingPresets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Missing template presets")
    }
}

impl std::error::Error for MissingPresets {}

/// Plan from local switch observations and native material samples.
/// No user-supplied folder names or paths are resolved from the inventory.
pub fn plan_profile(
    doc: &Document<Model>,
    root: &Path,
    profile: &Profile,
    palette: &Palette,
    locked: &HashSet<LaneId>,
) -> Result<Plan> {
    if !super::manifest::valid_template_code(&profile.code) {
        return Err("Invalid template code".into());
    }
    if let Some(index) = STYLES.iter().position(|s| s.0 == profile.code) {
        return plan(doc, root, Some(index), locked);
    }
    let seq = origin(doc)
        .and_then(|id| doc.sequences.get(id))
        .ok_or("Missing source")?;
    let profile = profile.for_frame(&seq.frame);
    build(
        doc,
        root,
        profile.layout(),
        Some((&profile, palette)),
        locked,
    )
}

fn build(
    doc: &Document<Model>,
    root: &Path,
    style: usize,
    custom: Option<(&Profile, &Palette)>,
    locked: &HashSet<LaneId>,
) -> Result<Plan> {
    let from = origin(doc).ok_or("Missing original timeline")?;
    let &(code, label, _) = STYLES.get(style).ok_or("Unknown template")?;
    let (code, label) = custom.map_or((code, label), |(p, _)| (p.code.as_str(), p.name.as_str()));
    // Only use explicitly published imports, never arbitrary open projects.
    // A new capture supersedes the old approximation without overwriting edits.
    let captured = root.join("开拍配方").join(code);
    let has_capture = captured.try_exists()?;
    if !has_capture
        && custom.is_some_and(|(p, palette)| {
            p.slots().iter().any(Option::is_some) && p.presets(palette).iter().all(Option::is_none)
        })
    {
        return Err(MissingPresets.into());
    }
    let mut recipe = if has_capture {
        Recipe::read(root, &captured, code)?
    } else {
        Recipe::load(root, style)?
    };
    if !recipe.roles.values().any(|kind| kind == "video")
        || !recipe.roles.values().any(|kind| kind == "caption")
    {
        return Err("Incomplete template roles".into());
    }
    let exact = recipe.matches(doc, from)
        && !doc
            .lanes
            .index()
            .of(from)
            .any(|(id, _)| locked.contains(&id));
    if !exact && !rows(doc, from).any(|(_, i)| adaptive::caption(doc, i, locked)) {
        return Ok(Plan::Captions);
    }
    if !has_capture && let Some((p, palette)) = custom {
        catalog::customize(root, &mut recipe, p, palette)?;
    }
    if let Some(m) = &recipe.manifest {
        if !exact && !m.can_adapt() {
            return Err("Manifest forbids approximation".into());
        }
        if has_capture || custom.is_none() {
            recipe.camera_peaks = m.camera_peaks();
        }
        if !m.caption_roles.is_empty() {
            recipe.anchors = placement::Anchors::manifest(&m.caption_roles);
        }
    }
    let family = catalog::family(style);
    let key = Binding {
        source: from.to_string(),
        style: code.into(),
        version: signature::version(doc, from, locked, &recipe, exact, family)?,
    };
    if let Some((id, _)) = doc
        .sequences
        .iter()
        .find(|(_, s)| binding(s).as_ref() == Some(&key))
    {
        return Ok(Plan::Select(id));
    }
    let mut draft = doc.begin(format!("一键包装 · {label}"), Origin(0));
    let id = draft.mint()?;
    let source = doc.sequences.get(from).ok_or("Missing source")?;
    let mut seq = Sequence::new(label, source.frame.clone());
    seq.background = if exact {
        recipe
            .doc
            .sequences
            .get(recipe.seq)
            .ok_or("Missing reference")?
            .background
            .clone()
    } else {
        source.background.clone()
    };
    seq.linkage = source.linkage;
    for marker in source.markers.iter().filter_map(Entry::known) {
        let mut copy = marker.clone();
        copy.id = draft.mint()?;
        seq.markers.push(Entry::Known(copy));
    }
    seq.residual
        .fields
        .push((FIELD.into(), Raw(serde_json::to_string(&key)?)));
    draft.sequences.insert(id, seq)?;
    draft.view.tabs.push(id);
    draft.view.showing = Some(id);
    let mut missing = 0;
    for font in &recipe.doc.fonts {
        if let Some(file) = font_source(font, &draft.fonts) {
            if !draft.fonts.iter().any(|f| Path::new(&f.path) == file) {
                draft.fonts.push(Font {
                    path: file.to_string_lossy().into_owned(),
                    ..font.clone()
                });
            }
        } else {
            missing += 1;
        }
    }
    if exact {
        let copies = copy_layers(&mut draft, &recipe.doc, recipe.seq, id, Some(&recipe))?;
        for (old, item) in rows(&recipe.doc, recipe.seq) {
            if let Some(limit) = entrance_limit(&recipe, old, item) {
                draft.items.update(copies[&old], |i| {
                    i.picture.offset_y.keys[0].value = limit;
                })?;
            }
        }
        // The P4 two-line blue opening covers the speaker at 16:9. Move only
        // that heading into the space above the face, leaving captions alone.
        if style == 1 && !has_capture {
            for (old, new) in copies {
                if recipe
                    .roles
                    .get(&old.to_string())
                    .is_some_and(|r| r == "title")
                {
                    draft.items.update(new, |i| {
                        if let Content::Title(t) = &mut i.content
                            && t.content.lines().count() > 1
                        {
                            t.font_size = t.font_size.min(0.090);
                            i.picture.offset_y.value = -0.36;
                        }
                    })?;
                }
            }
        }
    } else {
        let ids = copy_layers(&mut draft, doc, from, id, None)?;
        missing += adaptive::arrange(&mut draft, doc, from, id, &recipe, family, &ids, locked)?;
    }
    missing += offline_media(draft.tables(), id);
    Ok(Plan::Create(
        Box::new(draft),
        exact && (custom.is_none() || has_capture),
        missing,
    ))
}

/// A clean sample video has known speech timings even before the first pack.
/// Provide one reusable, caption-only version for the material shelf. Other
/// footage must supply its own captions and never inherits these words.
pub fn caption_version(
    doc: &Document<Model>,
    root: &Path,
    locked: &HashSet<LaneId>,
) -> Result<Draft<Model>> {
    let from = origin(doc).ok_or("Missing source")?;
    if doc.view.showing != Some(from)
        || rows(doc, from).count() != 1
        || doc
            .lanes
            .index()
            .of(from)
            .any(|(id, _)| locked.contains(&id))
    {
        return Err("Not a clean source".into());
    }
    let r = Recipe::load(root, 0)?;
    if !r.matches(doc, from)
        || !rows(&r.doc, r.seq).any(|(_, i)| adaptive::caption(&r.doc, i, &HashSet::new()))
    {
        return Err("Transcribe this source first".into());
    }
    let key = Binding {
        source: from.to_string(),
        style: "caption".into(),
        version: signature::version(doc, from, locked, &r, true, 0)?,
    };
    let mut d = doc.begin("字幕换装", Origin(0));
    if let Some((id, _)) = doc
        .sequences
        .iter()
        .find(|(_, s)| binding(s).as_ref() == Some(&key))
    {
        concat_doc::commands::apply(
            &mut d,
            &concat_doc::commands::Command::SelectTimeline { sequence: id },
        )?;
        return Ok(d);
    }
    let seq = d.mint()?;
    let mut version = Sequence::new(
        "字幕换装",
        doc.sequences.get(from).ok_or("Source")?.frame.clone(),
    );
    version
        .residual
        .fields
        .push((FIELD.into(), Raw(serde_json::to_string(&key)?)));
    d.sequences.insert(seq, version)?;
    d.view.tabs.push(seq);
    d.view.showing = Some(seq);
    copy_layers(&mut d, doc, from, seq, None)?;
    for (src, _) in r.doc.lanes.index().of(r.seq) {
        let Some(look) = r.doc.lanes.get(src).and_then(|l| l.captions.clone()) else {
            continue;
        };
        let lane = adaptive::lane(&mut d, seq, true)?;
        d.lanes.update(lane, |l| l.captions = Some(look))?;
        for (id, _, _) in r.doc.items.index().on_lane(src) {
            let original = r.doc.items.get(id).ok_or("Caption")?;
            if !adaptive::caption(&r.doc, original, &HashSet::new()) {
                continue;
            }
            let mut item = original.with_new_ids(&mut d)?;
            item.lane = lane;
            item.link = None;
            let new = d.mint()?;
            d.items.insert(new, item)?;
        }
    }
    Ok(d)
}
