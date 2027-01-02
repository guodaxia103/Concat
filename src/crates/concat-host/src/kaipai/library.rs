// SPDX-License-Identifier: AGPL-3.0-or-later
//! Read-only local library. A synthetic draft goes through the same converter
//! as a real import. Never execute a package, follow links or request a URL.
use super::{fonts, resources, visuals};
pub mod history;
use concat_doc::{
    Document,
    model::{Model, Title},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

/// Native samples alongside the converter's source-to-item map.
pub struct Library {
    /// Converted clips and the audit mapping back to material ids.
    pub samples: Option<(Document<Model>, Value)>,
    /// Audio packages with their local files.
    pub audio: Vec<(String, PathBuf)>,
    /// Installed ids, including those with no renderer.
    pub packages: Vec<String>,
}

fn dirs(root: &Path) -> Vec<(String, PathBuf)> {
    let mut paths = BTreeMap::new();
    let Ok(base) = root.canonicalize() else {
        return vec![];
    };
    let Ok(mut entries) = fs::read_dir(root) else {
        return vec![];
    };
    for e in entries.by_ref().take(10000).flatten() {
        let id = e.file_name().to_string_lossy().into_owned();
        if id.parse::<u64>().is_ok()
            && id.bytes().all(|v| v.is_ascii_digit())
            && e.file_type().is_ok_and(|t| t.is_dir())
            && e.path().canonicalize().is_ok_and(|p| p.starts_with(&base))
        {
            paths.insert(id, e.path());
        }
    }
    if entries.next().is_some() {
        log::warn!("KaiPai resource root scan truncated at 10000 entries");
    }
    paths.into_iter().collect()
}

fn sounds(
    base: &Path,
    dir: &Path,
    depth: u8,
    budget: &mut usize,
    files: &mut Vec<PathBuf>,
) -> bool {
    if depth == 0 {
        return true;
    }
    let mut truncated = false;
    for file in fs::read_dir(dir).into_iter().flatten() {
        if *budget == 0 {
            return true;
        }
        *budget -= 1;
        let Ok(file) = file else { continue };
        let Ok(kind) = file.file_type() else { continue };
        let path = file.path();
        if kind.is_dir()
            && path
                .canonicalize()
                .is_ok_and(|p| base.canonicalize().is_ok_and(|base| p.starts_with(base)))
        {
            truncated |= sounds(base, &path, depth - 1, budget, files);
        } else if kind.is_file()
            && path.extension().and_then(|s| s.to_str()).is_some_and(|s| {
                matches!(
                    s.to_ascii_lowercase().as_str(),
                    "mp3" | "aac" | "wav" | "m4a" | "flac" | "ogg"
                )
            })
        {
            files.push(path);
        }
    }
    truncated
}

fn package_sounds(dir: &Path, remaining: &mut usize, files: &mut Vec<PathBuf>) -> bool {
    if *remaining == 0 {
        return true;
    }
    let allowance = (*remaining).min(4096);
    let mut left = allowance;
    let truncated = sounds(dir, dir, 8, &mut left, files);
    *remaining -= allowance - left;
    truncated
}

fn field<'a, 'b>(node: roxmltree::Node<'a, 'b>, name: &str) -> Option<roxmltree::Node<'a, 'b>> {
    node.children()
        .find(|n| n.has_tag_name("key") && n.text() == Some(name))?
        .next_sibling_element()
}
fn rgba(s: &str) -> Option<String> {
    let nums = s
        .split(',')
        .take(6)
        .map(|v| v.trim().parse::<u8>().ok())
        .collect::<Option<Vec<_>>>()?;
    let [opacity, r, g, b, a] = nums.as_slice() else {
        return None;
    };
    let alpha = (u16::from(*a) * u16::from((*opacity).min(100)) + 50) / 100;
    Some(format!("#{r:02x}{g:02x}{b:02x}{alpha:02x}"))
}

fn lines(xml: &str, fonts: &BTreeMap<String, String>) -> Option<Vec<Value>> {
    // Skip the plist declaration and external DTD. Only the known data fields are read.
    let xml = &xml[xml.find("<plist")?..];
    let doc = roxmltree::Document::parse(xml).ok()?;
    let mut out = vec![];
    for lines in doc
        .descendants()
        .filter(|n| n.has_tag_name("key") && n.text() == Some("Lines"))
    {
        for line in lines
            .next_sibling_element()?
            .children()
            .filter(|n| n.has_tag_name("dict"))
        {
            let get = |key| field(line, key).and_then(|n| n.text()).unwrap_or("");
            let text = get("TextString");
            let mut p = json!({"text":if text.trim().is_empty(){"今天一起剪视频".to_owned()}else{text.chars().take(64).collect()},
                "fontID":fonts.get(get("FontLibrary")).map_or("0",String::as_str),
                "textColor":rgba(get("ORGBA")).unwrap_or_else(||"#ffffffff".into()),
                "isVertical":get("Horizontal")=="0","isBold":get("Bold")=="1","isItalic":get("Italic")=="1"});
            if let Some(layers) = field(line, "LayerStyleConfigs") {
                for layer in layers.children().filter(|n| n.has_tag_name("dict")) {
                    for (key, enabled, color) in [
                        (
                            "BackgroundColorConfig",
                            "showTextColorBackground",
                            "textBackgroundColor",
                        ),
                        ("GlowConfig", "showGlow", "glowColor"),
                        ("ShadowConfig", "showShadow", "shadowColor"),
                        ("StrokeConfig", "showStroke", "strokeColor"),
                    ] {
                        if let Some(style) = field(layer, key)
                            && field(style, "Enable")
                                .is_some_and(|n| n.has_tag_name("true") || n.text() == Some("1"))
                        {
                            p[enabled] = json!(true);
                            if let Some(c) =
                                field(style, "ORGBA").and_then(|n| n.text()).and_then(rgba)
                            {
                                p[color] = json!(c);
                            }
                        }
                    }
                }
            }
            out.push(p);
            if out.len() == 16 {
                return Some(out);
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Rescan installed packages on a worker. Unknown packages are not offered
/// as editable presets. The host only probes verified local image files.
pub fn scan() -> Result<Library, String> {
    let mut library = Library {
        samples: None,
        audio: vec![],
        packages: vec![],
    };
    let roots = fonts::roots()
        .filter_map(|p| p.parent().map(Path::to_owned))
        .filter(|p| p.is_dir())
        .collect::<Vec<_>>();
    let merged = |folder: &str| {
        let mut all = BTreeMap::new();
        for root in roots.iter().rev() {
            all.extend(dirs(&root.join(folder)));
        }
        all
    };
    let mut labels = BTreeMap::new();
    let mut bubbles = Vec::new();
    let mut scenes = Vec::new();
    let mut add = |kind: &str, id: &str, parts: Vec<Value>, animation: Value| {
        let at = bubbles.len() * 3000;
        bubbles.push(json!({"itemId":format!("{kind}:{id}"),"type":if kind=="sticker"{2}else{6},
        "startTime":at,"endTime":at+3000,"materialID":if kind=="font"{0}else{id.parse::<u64>().unwrap_or_default()},
        "animation":animation,"bubbleFormula":{"relativeCenterX":0.5,"relativeCenterY":0.54,"zoomScale":1.0,"textPieceFormulas":parts}}));
    };
    for (id, _) in merged("Fonts") {
        if let Some((family, _)) = fonts::resolve(&id) {
            labels.insert(family, id.clone());
            add(
                "font",
                &id,
                vec![json!({"text":"山海之间  Aa 123","fontID":id,"textColor":"#ffffffff"})],
                Value::Null,
            );
        }
    }
    let mut remaining = 65_536;
    let mut truncated = false;
    for (id, dir) in merged("Packages") {
        library.packages.push(id.clone());
        match id.get(..3) {
            Some("605") => {
                if let Some(path) = visuals::resolve(id.parse().unwrap(), "ar/configuration.plist")
                    && fs::metadata(&path).is_ok_and(|m| m.len() <= 2_000_000)
                    && let Ok(xml) = fs::read_to_string(path)
                    && let Some(parts) = lines(&xml, &labels)
                {
                    add("text", &id, parts, Value::Null);
                }
            }
            Some("610") => {
                let key = if id == "610112496" {
                    "endingAnimation"
                } else {
                    "openingAnimation"
                };
                add(
                    "motion",
                    &id,
                    vec![json!({"text":"看见每一次变化","textColor":"#ffffffff"})],
                    json!({(key):{"materialId":id.parse::<u64>().unwrap(),"duration":650}}),
                );
            }
            Some("606") => add("sticker", &id, vec![], Value::Null),
            Some("604") if matches!(id.as_str(), "604049527" | "604000528" | "604000627") => {
                let at = scenes.len() * 3000;
                scenes.push(json!({"itemId":format!("effect:{id}"),"sceneId":id.parse::<u64>().unwrap(),"startTime":at,"endTime":at+3000}));
            }
            _ => {
                let mut paths = vec![];
                truncated |= package_sounds(&dir, &mut remaining, &mut paths);
                paths.sort();
                for path in paths {
                    library.audio.push((id.clone(), path));
                }
            }
        }
    }
    if truncated {
        log::warn!("KaiPai audio scan budget exhausted, some local sounds may be missing");
    }
    if !bubbles.is_empty() || !scenes.is_empty() {
        let draft = json!({"format":"actionstudio.kpfTimeline","type":"kpfTimelineDraft","schemaVersion":2,
            "app":{"projectMaterials":[]},"timeline":{"timelineVersion":3,"size":{"width":1920,"height":1080},
            "medias":[],"bubbles":bubbles,"scenes":scenes}});
        let plan = concat_import::kaipai::plan_with_resources(
            &draft,
            |s| crate::media::probe(s).ok().map(|m| m.to_new_media()),
            fonts::resolve,
            visuals::resolve,
            &mut resources::Local::default(),
        )?;
        library.samples = Some((plan.document, plan.report));
    }
    Ok(library)
}

/// Render with the same run colours, stroke and plate as the title painter.
pub fn preview(fonts: &concat_text::Fonts, title: &Title) -> Option<Vec<u8>> {
    let mut style = crate::titles::title_style(title);
    style.font_size = 0.19;
    style.max_width = 0.94;
    concat_text::render_over(fonts, &style, 400, 200, "#25262b").ok()
}

/// Paint straight RGBA for a material card without routing it through a PNG.
pub fn preview_frame(
    fonts: &concat_text::Fonts,
    title: &Title,
) -> Option<concat_text::RenderedFrame> {
    let mut style = crate::titles::title_style(title);
    style.font_size = 0.19;
    style.max_width = 0.94;
    let mut frame = concat_text::render_frame(fonts, &style, 400, 200).ok()?;
    // Match preview()'s opaque background even over a selected tile.
    for px in frame.rgba.chunks_exact_mut(4) {
        let alpha = u32::from(px[3]);
        for (channel, bg) in px.iter_mut().zip([0x25, 0x26, 0x2b]) {
            *channel = ((u32::from(*channel) * alpha + bg * (255 - alpha) + 127) / 255) as u8;
        }
        px[3] = 255;
    }
    Some(frame)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn audio_scan_shares_its_budget_across_packages_and_nested_directories() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("nested");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("sound.wav"), []).unwrap();
        let mut files = Vec::new();
        let mut left = 3;
        assert!(!package_sounds(root.path(), &mut left, &mut files));
        assert_eq!(left, 1);
        assert!(package_sounds(root.path(), &mut left, &mut files));
        assert_eq!(left, 0);
        assert!(package_sounds(&dir, &mut left, &mut files));
        assert_eq!(files, [dir.join("sound.wav")]);
    }
    #[test]
    fn plist_styles_are_data_only() {
        let xml = r#"<plist><dict><key>Lines</key><array><dict><key>TextString</key><string>甲 &amp; 乙</string><key>ORGBA</key><string>50,255,200,0,255</string><key>LayerStyleConfigs</key><array><dict><key>ShadowConfig</key><dict><key>Enable</key><true/></dict></dict></array></dict></array></dict></plist>"#;
        let p = lines(xml, &BTreeMap::new()).unwrap();
        assert_eq!(p[0]["text"], "甲 & 乙");
        assert_eq!(p[0]["textColor"], "#ffc80080");
        assert_eq!(p[0]["showShadow"], true);
        assert!(lines("<plist>broken", &BTreeMap::new()).is_none());
    }
}
