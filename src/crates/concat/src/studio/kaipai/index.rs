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
    if reader.format() == Some(image::ImageFormat::WebP) {
        let frame = media::frame_at(path.to_str()?, 0., None).ok()?;
        let im =
            image::RgbaImage::from_raw(frame.width(), frame.height(), frame.pixels().to_vec())?;
        return Some(
            image::DynamicImage::ImageRgba8(im)
                .thumbnail(360, 360)
                .to_rgba8(),
        );
    }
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
        for row in v["templates"].as_array().into_iter().flatten().take(500) {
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
        let detail = if animated || kind == "sticker" {
            asset_text("kaipai.motion")
        } else {
            asset_text("kaipai.static")
        };
        let title = doc_view::title(&first.item);
        let name = match kind {
            "font" => title.map(|v| v.font_family.clone()).unwrap_or_default(),
            "sticker" => asset_text("kaipai.rays"),
            "effect" => first.item.name.clone(),
            "motion" => asset_text("kaipai.motion"),
            _ => title
                .map(|v| v.content.replace('\n', " "))
                .unwrap_or_default(),
        };
        let detail = if kind == "effect" {
            asset_text("kaipai.approx")
        } else {
            detail
        };
        let action = Action::Layers(items);
        let key = if kind == "caption" { "text" } else { kind };
        self.assets.insert(
            format!("{key}:{id}"),
            Asset {
                group: kind,
                name,
                detail: format!("{detail} · {id}"),
                action,
                image: None,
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
                    group: "dress",
                    name: name.clone(),
                    detail: format!("{layout} · {variant}"),
                    action: Action::Layers(caption.clone()),
                    image: None,
                },
            );
        }
        heading.extend(caption);
        self.assets.insert(
            format!("template:{code}"),
            Asset {
                group: "template",
                name,
                detail: format!("{layout} · {variant}"),
                action: Action::Layers(heading),
                image: None,
            },
        );
    }

    fn projects(&mut self, root: &Path) {
        let mut dirs: Vec<_> = fs::read_dir(root)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .take(500)
            .map(|e| e.path())
            .collect();
        dirs.sort();
        for dir in &dirs {
            self.catalog(&dir.join("在线模板对照"));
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
                group: "dress",
                name,
                detail: format!("{} · {}", s.layout, s.variant),
                action: Action::Layers(sample),
                image: None,
            });
        }
        // A material observed during a template switch is evidence of a look,
        // never a replacement for a complete timeline or a verified sample.
        for row in gallery::inventory() {
            let code = &row.code;
            let prefix = format!("dress:{code}:");
            if self.assets.keys().any(|k| k.starts_with(&prefix)) {
                continue;
            }
            if let Some(parts) = row.candidate.iter().find_map(|id| {
                let asset = self.assets.get(&format!("text:{id}"))?;
                if let Action::Layers(p) = &asset.action {
                    Some(p.clone())
                } else {
                    None
                }
            }) {
                self.assets.insert(
                    format!("{prefix}inferred"),
                    Asset {
                        group: "dress",
                        name: row.name.clone(),
                        detail: format!("{} · {code}", asset_text("kaipai.inferred")),
                        action: Action::Layers(parts),
                        image: None,
                    },
                );
            }
        }
        for (id, (name, cover)) in &self.covers {
            let image = cover.as_ref().and_then(|p| picture(p));
            let prefix = format!("template:{id}:");
            let mut matched = false;
            for (_, asset) in self
                .assets
                .iter_mut()
                .filter(|(k, _)| k.starts_with(&prefix))
            {
                asset.image = image.clone();
                matched = true;
            }
            if !matched
                && image.is_some()
                && !self
                    .assets
                    .keys()
                    .any(|k| k.starts_with(&format!("dress:{id}:")))
            {
                self.assets.insert(
                    format!("cover:{id}"),
                    Asset {
                        group: "cover",
                        name: name.clone(),
                        detail: format!("{} · {id}", asset_text("kaipai.only")),
                        action: Action::Cover,
                        image,
                    },
                );
            }
        }
    }

    fn paint(&mut self) {
        let mut fonts = concat_text::Fonts::new();
        let mut loaded = HashSet::new();
        for asset in self.assets.values_mut() {
            if asset.image.is_some() {
                continue;
            }
            match &asset.action {
                Action::Layers(layers) => {
                    let Some(p) = layers.first() else { continue };
                    if let Some(title) = doc_view::title(&p.item) {
                        if let Some((_, path)) = &p.font
                            && loaded.insert(path.clone())
                        {
                            fonts.add_file(Path::new(path));
                        }
                        asset.image = library::preview(&fonts, title)
                            .and_then(|bytes| image::load_from_memory(&bytes).ok())
                            .map(|im| im.to_rgba8());
                    } else if let Some(media) = &p.media {
                        asset.image = picture(Path::new(&media.path));
                    }
                }
                _ => {}
            }
            if matches!(asset.group, "cut" | "effect") && asset.image.is_none() {
                asset.image = Some(diagram(&asset.action));
            }
        }
    }
}

// Compact diagrams of the mapped motion or matte. These are not vendor covers.
fn diagram(action: &Action) -> image::RgbaImage {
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
        let gain = match action {
            Action::Push => {
                if x > 0.53 {
                    rgb = [217., 160., 111.]
                }
                if (x - 0.53).abs() < 0.01 {
                    rgb = [250.; 3]
                }
                1.
            }
            Action::Camera(small) => {
                let (c, r) = if *small { (0.75, 0.14) } else { (0.5, 0.40) };
                if (x - 0.5).abs() > r || (y - c).abs() > r {
                    0.22
                } else {
                    1.
                }
            }
            Action::Layers(parts) if parts[0].item.name.contains("压暗") => 1. - 0.9 * y.powi(3),
            _ => {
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

pub(super) fn scan() -> Result<Vec<Asset>, String> {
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
                group: "audio",
                name,
                detail: format!("{} · {id}", asset_text("kaipai.play")),
                action: Action::Audio(path),
                image: None,
            },
        );
    }
    for (id, key, group, action) in [
        ("603000300", "push", "cut", Action::Push),
        ("604000600", "shrink", "effect", Action::Camera(false)),
        ("604083079", "window", "effect", Action::Camera(true)),
    ] {
        if data.packages.iter().any(|p| p == id) {
            index.assets.insert(
                format!("{group}:{id}"),
                Asset {
                    group,
                    name: asset_text(&format!("kaipai.{key}")),
                    detail: format!("{} · {id}", asset_text("kaipai.approx")),
                    action,
                    image: None,
                },
            );
        }
    }
    if let Some(path) = dirs::video_dir() {
        index.projects(&path.join("Concat"));
    }
    index.paint();
    Ok(index.assets.into_values().collect())
}
