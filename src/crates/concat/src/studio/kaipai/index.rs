// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;
use concat_host::kaipai::library;
use serde_json::Value;
use std::fs;

fn parts(doc: &Doc, record: &Value, imported: bool) -> Vec<Part> {
    record["items"]
        .as_array()
        .into_iter()
        .flatten()
        .take(32)
        .filter_map(|row| {
            let id = doc_view::parse::<ItemId>(row["id"].as_str()?)?;
            let item = doc_view::item(doc, id)?.clone();
            // Imported projects may supply title samples only, never arbitrary
            // file references, executable packages or links to another clip.
            if imported
                && (doc_view::title(&item).is_none()
                    || item.media().next().is_some()
                    || !item.effects.is_empty()
                    || !item.filters.is_empty()
                    || !item.masks.is_empty())
            {
                return None;
            }
            let font = doc_view::title(&item)
                .and_then(|title| doc.fonts.iter().find(|f| f.family == title.font_family))
                .and_then(|f| {
                    concat_host::kaipai::material(&f.path, "Fonts")
                        .map(|p| (f.family.clone(), p.to_string_lossy().into_owned()))
                });
            let mut media = doc_view::media_of(doc, &item).cloned();
            if let Some(m) = &mut media {
                m.path = concat_host::kaipai::material(&m.path, "Packages")?
                    .to_string_lossy()
                    .into_owned();
            }
            Some(Part { item, media, font })
        })
        .collect()
}

fn value(path: &Path) -> Option<Value> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > 16 * 1024 * 1024 {
        return None;
    }
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

pub(super) fn picture(path: &Path) -> Option<image::RgbaImage> {
    if !fs::metadata(path).is_ok_and(|m| m.len() < 12 * 1024 * 1024) {
        return None;
    }
    let mut reader = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    // Enforce the same dimensions and allocation limits for WebP, PNG and JPEG.
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(80 * 1024 * 1024);
    reader.limits(limits);
    Some(reader.decode().ok()?.thumbnail(360, 360).to_rgba8())
}

#[derive(Default)]
struct Index {
    assets: BTreeMap<String, Asset>,
    covers: BTreeMap<String, (String, Option<PathBuf>)>,
}

impl Index {
    fn catalog(&mut self, root: &Path) {
        let Some(v) = value(&root.join("catalog.json")) else {
            return;
        };
        for row in v["templates"].as_array().into_iter().flatten() {
            if row["published"] != true {
                continue;
            }
            let (Some(key), Some(name)) = (row["id"].as_str(), row["name"].as_str()) else {
                continue;
            };
            let cover = row["cover"].as_str().and_then(|s| {
                let name = Path::new(s).file_name()?;
                let file = root.join("covers").join(name).canonicalize().ok()?;
                file.starts_with(root.canonicalize().ok()?).then_some(file)
            });
            self.covers.insert(key.into(), (name.into(), cover));
        }
    }

    fn add(&mut self, kind: &'static str, id: &str, items: Vec<Part>, animated: bool) {
        let Some(first) = items.first() else { return };
        if kind == "motion" && !animated {
            return;
        }
        let detail_key = if kind == "effect" {
            "kaipai.approx"
        } else if animated || kind == "sticker" {
            "kaipai.motion"
        } else {
            "kaipai.static"
        };
        let title = doc_view::title(&first.item);
        let (name_key, name) = match kind {
            "font" => ("", title.map(|v| v.font_family.clone()).unwrap_or_default()),
            "sticker" => ("kaipai.rays", String::new()),
            "effect" => ("", first.item.name.clone()),
            "motion" => ("kaipai.motion", String::new()),
            _ => (
                "",
                title
                    .map(|v| v.content.replace('\n', " "))
                    .unwrap_or_default(),
            ),
        };
        let action = Action::Layers(items);
        let key = if kind == "caption" { "text" } else { kind };
        self.assets.insert(
            format!("{key}:{id}"),
            Asset {
                package_id: Some(id.into()),
                group: kind,
                name,
                name_key,
                detail_key,
                detail: id.into(),
                action,
            },
        );
    }

    fn imported(&mut self, path: &Path) {
        let Some(report) = value(&path.join("kaipai-import.json")) else {
            return;
        };
        let sampler = path.join("kaipai-library.json").is_file();
        let template = report["template"].as_str().unwrap_or_default();
        if !sampler && !template.starts_with("SEC") {
            return;
        }
        let file = path.join("project.concat");
        if !fs::symlink_metadata(&file).is_ok_and(|m| m.is_file() && m.len() < 32 * 1024 * 1024) {
            return;
        }
        let Some(doc) = fs::read(file)
            .ok()
            .and_then(|b| concat_doc::file::read(&b).ok())
            .map(|o| o.document)
        else {
            return;
        };
        let mut heading = vec![];
        let mut caption = vec![];
        let mut formulas = std::collections::BTreeSet::new();
        let mut best = 0;
        for record in report["objects"]
            .as_array()
            .into_iter()
            .flatten()
            .take(4096)
        {
            let kind = match record["kind"].as_str() {
                Some("caption") => "caption",
                Some("title") => "text",
                _ => continue,
            };
            let Some(id) = record["material"].as_u64().map(|id| id.to_string()) else {
                continue;
            };
            if sampler
                && !record["source"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("sample-"))
            {
                continue;
            }
            let animated = record["status"] == "editable-animated";
            let sample = parts(&doc, record, true);
            if sample.is_empty() {
                continue;
            }
            if sampler {
                if self.assets.contains_key(&format!("text:{id}")) {
                    self.add(kind, &id, sample, animated);
                }
            } else if kind == "text" && heading.is_empty() {
                heading = sample;
            } else if kind == "caption" {
                if let Some(id) = record["formula"].as_str().filter(|v| v.starts_with("STM")) {
                    formulas.insert(id.to_owned());
                }
                if self.assets.contains_key(&format!("text:{id}")) && animated {
                    self.add(kind, &id, sample.clone(), true);
                }
                // Avoid choosing a 200 ms greeting as the template's example.
                let score = (record["endMs"].as_i64().unwrap_or_default()
                    - record["startMs"].as_i64().unwrap_or_default())
                .clamp(0, 2500)
                    + if animated { 700 } else { 0 };
                if score > best {
                    best = score;
                    caption = sample;
                }
            }
        }
        if sampler || heading.is_empty() {
            return;
        }
        let name = self
            .covers
            .get(template)
            .map(|v| v.0.clone())
            .unwrap_or_else(|| {
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .replace("P4 · ", "")
            });
        let variant = formulas.into_iter().collect::<Vec<_>>().join("+");
        let width = report["frame"]["width"].as_u64().unwrap_or_default();
        let height = report["frame"]["height"].as_u64().unwrap_or_default();
        let layout = if width < height {
            "9:16"
        } else if width == height {
            "1:1"
        } else {
            "16:9"
        };
        let code = format!("{template}:{layout}:{variant}");
        if !caption.is_empty() {
            self.assets.insert(
                format!("dress:{code}"),
                Asset {
                    package_id: None,
                    group: "dress",
                    name: name.clone(),
                    name_key: "",
                    detail_key: "",
                    detail: format!("{layout} · {variant}"),
                    action: Action::Layers(caption.clone()),
                },
            );
        }
        heading.extend(caption);
        self.assets.insert(
            format!("template:{code}"),
            Asset {
                package_id: None,
                group: "template",
                name,
                name_key: "",
                detail_key: "",
                detail: format!("{layout} · {variant}"),
                action: Action::Layers(heading),
            },
        );
    }

    fn projects(&mut self, root: &Path, rows: &[Arc<gallery::Row>]) {
        let mut dirs: Vec<_> = fs::read_dir(root)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.path())
            .collect();
        dirs.sort();
        for dir in &dirs {
            self.catalog(dir);
            self.catalog(&dir.join("在线模板对照")); // Legacy archive layout
        }
        for dir in dirs {
            self.imported(&dir);
        }
        for s in library::history::captions() {
            let sample = parts(&s.document, &s.record, false);
            if sample.is_empty() {
                continue;
            }
            let name = self
                .covers
                .get(&s.template)
                .map(|v| v.0.clone())
                .unwrap_or_else(|| s.template.clone());
            let key = format!("dress:{}:{}:{}", s.template, s.layout, s.variant);
            self.assets.entry(key).or_insert_with(|| Asset {
                package_id: None,
                group: "dress",
                name,
                name_key: "",
                detail_key: "",
                detail: format!("{} · {}", s.layout, s.variant),
                action: Action::Layers(sample),
            });
        }
        // A material observed during a template switch is evidence of a look,
        // never a replacement for a complete timeline or a verified sample.
        for row in rows {
            let code = &row.code;
            let prefix = format!("dress:{code}:");
            if self
                .assets
                .range(prefix.clone()..)
                .next()
                .is_some_and(|(key, _)| key.starts_with(&prefix))
            {
                continue;
            }
            if let Some((parts, source)) = row.caption_material().and_then(|id| {
                let asset = self.assets.get(&format!("text:{id}"))?;
                if let Action::Layers(p) = &asset.action {
                    Some((p.clone(), id.to_owned()))
                } else {
                    None
                }
            }) {
                self.assets.insert(
                    format!("{prefix}inferred"),
                    Asset {
                        package_id: Some(source),
                        group: "dress",
                        name: row.name.clone(),
                        name_key: "",
                        detail_key: "kaipai.inferred",
                        detail: code.clone(),
                        action: Action::Layers(parts),
                    },
                );
            }
        }
        // The gallery owns cover decoding. Keep only the legacy catalogue
        // metadata here, including entries without an applicable preset.
        for (id, (name, cover)) in &self.covers {
            if cover.is_some()
                && ["template", "dress"].iter().all(|kind| {
                    let prefix = format!("{kind}:{id}:");
                    self.assets
                        .range(prefix.clone()..)
                        .next()
                        .is_none_or(|(key, _)| !key.starts_with(&prefix))
                })
            {
                self.assets.insert(
                    format!("cover:{id}"),
                    Asset {
                        package_id: None,
                        group: "cover",
                        name: name.clone(),
                        name_key: "",
                        detail_key: "kaipai.only",
                        detail: id.clone(),
                        action: Action::Cover,
                    },
                );
            }
        }
    }
}

// A 400x200 RGBA preview is 312.5 KiB. Bound the cache to about 20 MiB
// per scan, including the images referenced by the card model.
pub(super) const MAX_PREVIEWS: usize = 64;
type Pixels = SharedPixelBuffer<Rgba8Pixel>;

#[derive(Default)]
pub(super) struct Painter {
    fonts: Option<concat_text::Fonts>,
    loaded: HashSet<String>,
    recent: std::collections::VecDeque<(usize, Pixels)>,
}

impl Painter {
    pub(super) fn paint(
        &mut self,
        assets: &[Asset],
        key: usize,
    ) -> Option<(Pixels, Option<usize>)> {
        let asset = assets.get(key)?;
        let text_source =
            |a: &Asset| matches!(a.group, "text" | "caption" | "dress") && a.package_id.is_some();
        let cached = self
            .recent
            .iter()
            .find(|(id, _)| {
                *id == key
                    || (text_source(asset)
                        && text_source(&assets[*id])
                        && assets[*id].package_id == asset.package_id)
            })
            .map(|(_, pixels)| pixels.clone());
        let image = cached.or_else(|| self.render(asset))?;
        self.recent.retain(|(old, _)| *old != key);
        self.recent.push_back((key, image.clone()));
        let expired = if self.recent.len() > MAX_PREVIEWS {
            self.recent.pop_front().map(|(id, _)| id)
        } else {
            None
        };
        Some((image, expired))
    }

    fn render(&mut self, asset: &Asset) -> Option<Pixels> {
        if let Action::Layers(layers) = &asset.action {
            let p = layers.first()?;
            if let Some(title) = doc_view::title(&p.item) {
                let fonts = self.fonts.get_or_insert_with(concat_text::Fonts::new);
                if let Some((_, path)) = &p.font
                    && self.loaded.insert(path.clone())
                {
                    fonts.add_file(Path::new(path));
                }
                let frame = library::preview_frame(fonts, title)?;
                let im = image::RgbaImage::from_raw(frame.width, frame.height, frame.rgba)?;
                return Some(pixels(if im.width() > 400 || im.height() > 200 {
                    image::DynamicImage::ImageRgba8(im)
                        .thumbnail(400, 200)
                        .to_rgba8()
                } else {
                    im
                }));
            }
            if let Some(media) = &p.media
                && let Some(image) = picture(Path::new(&media.path))
            {
                return Some(pixels(image));
            }
        }
        Diagram::for_asset(asset).map(|kind| pixels(diagram(kind)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Diagram {
    Push,
    ZoomOut,
    Inset,
    BottomShade,
    Focus,
}

impl Diagram {
    fn for_asset(asset: &Asset) -> Option<Self> {
        // The host sampler emits these scene IDs in kpfTimelineDraft v2
        // (timeline v3). Layer labels are editable and may be translated.
        match (&asset.action, asset.group, asset.package_id.as_deref()) {
            (Action::Push, "cut", _) => Some(Self::Push),
            (Action::Camera(false), "effect", _) => Some(Self::ZoomOut),
            (Action::Camera(true), "effect", _) => Some(Self::Inset),
            (Action::Layers(_), "effect", Some("604049527")) => Some(Self::BottomShade),
            (Action::Layers(_), "effect", Some("604000528" | "604000627")) => Some(Self::Focus),
            _ => None,
        }
    }
}

// Compact diagrams of the mapped motion or matte. These are not vendor covers.
fn diagram(kind: Diagram) -> image::RgbaImage {
    let mut pixels = image::RgbaImage::new(240, 136);
    for (x, y, px) in pixels.enumerate_pixels_mut() {
        let (x, y) = (x as f32 / 240., y as f32 / 136.);
        let sky = [96., 167., 196.];
        let land = [46., 92., 91.];
        let mut rgb = if y > 0.75 - 0.35 * (1. - (x - 0.63).abs() * 2.) {
            land
        } else {
            sky
        };
        let gain = match kind {
            Diagram::Push => {
                if x > 0.53 {
                    rgb = [217., 160., 111.]
                }
                if (x - 0.53).abs() < 0.01 {
                    rgb = [250.; 3]
                }
                1.
            }
            Diagram::ZoomOut | Diagram::Inset => {
                let (c, r) = if kind == Diagram::Inset {
                    (0.75, 0.14)
                } else {
                    (0.5, 0.40)
                };
                if (x - 0.5).abs() > r || (y - c).abs() > r {
                    0.22
                } else {
                    1.
                }
            }
            Diagram::BottomShade => 1. - 0.9 * y.powi(3),
            Diagram::Focus => {
                if (x - 0.5).powi(2) * 3. + (y - 0.48).powi(2) > 0.12 {
                    0.28
                } else {
                    1.
                }
            }
        };
        *px = image::Rgba([
            (rgb[0] * gain) as u8,
            (rgb[1] * gain) as u8,
            (rgb[2] * gain) as u8,
            255,
        ]);
    }
    pixels
}

// Local package shelf mappings as of 703d5a46. These are user-invoked
// approximations, independent of draft import (603000300 imports as a hard cut).
// The camera presets edit the selected clip's transform, not the canvas.
const SHELF_ACTIONS: [(&str, &str, &str, Action); 3] = [
    ("603000300", "kaipai.push", "cut", Action::Push),
    (
        "604000600",
        "kaipai.shrink",
        "effect",
        Action::Camera(false),
    ),
    ("604083079", "kaipai.window", "effect", Action::Camera(true)),
];

pub(super) fn scan(rows: &[Arc<gallery::Row>]) -> Result<Vec<Asset>, String> {
    let data = library::scan()?;
    let mut index = Index::default();
    if let Some((doc, report)) = data.samples {
        for r in report["objects"].as_array().into_iter().flatten() {
            if let Some((kind, id)) = r["source"].as_str().and_then(|s| s.split_once(':')) {
                let group = match kind {
                    "text" => "text",
                    "font" => "font",
                    "motion" => "motion",
                    "effect" => "effect",
                    "sticker" => "sticker",
                    _ => continue,
                };
                index.add(
                    group,
                    id,
                    parts(&doc, r, false),
                    r["status"] == "editable-animated",
                );
            }
        }
    }
    for (id, path) in data.audio {
        if !path.is_file() {
            continue;
        }
        let name = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        index.assets.insert(
            format!("audio:{}", path.display()),
            Asset {
                package_id: None,
                group: "audio",
                name,
                name_key: "",
                detail_key: "kaipai.play",
                detail: id,
                action: Action::Audio(path),
            },
        );
    }
    for (id, key, group, action) in SHELF_ACTIONS {
        if data.packages.iter().any(|p| p == id) {
            index.assets.insert(
                format!("{group}:{id}"),
                Asset {
                    package_id: Some(id.into()),
                    group,
                    name: String::new(),
                    name_key: key,
                    detail_key: "kaipai.approx",
                    detail: id.to_string(),
                    action,
                },
            );
        }
    }
    if let Some(path) = dirs::video_dir() {
        index.projects(&path.join("Concat"), rows);
    }
    Ok(index.assets.into_values().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagrams_follow_shelf_actions_and_sample_ids_not_labels() {
        for (id, _, group, action) in SHELF_ACTIONS {
            let expected = match id {
                "603000300" => Diagram::Push,
                "604000600" => Diagram::ZoomOut,
                "604083079" => Diagram::Inset,
                _ => panic!("unverified shelf action {id}"),
            };
            let asset = Asset {
                package_id: Some(id.into()),
                name: "Translated".into(),
                name_key: "",
                detail_key: "",
                detail: String::new(),
                group,
                action,
            };
            assert_eq!(Diagram::for_asset(&asset), Some(expected));
        }
        let mut asset = Asset {
            package_id: None,
            name: "压暗".into(),
            name_key: "",
            detail_key: "",
            detail: String::new(),
            group: "effect",
            action: Action::Layers(Vec::new()),
        };
        for (id, expected) in [
            ("604049527", Some(Diagram::BottomShade)),
            ("604000528", Some(Diagram::Focus)),
            ("604000627", Some(Diagram::Focus)),
            ("unknown", None),
        ] {
            asset.package_id = Some(id.into());
            assert_eq!(Diagram::for_asset(&asset), expected);
        }
    }
}
