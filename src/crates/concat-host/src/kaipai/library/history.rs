// SPDX-License-Identifier: AGPL-3.0-or-later
//! Read only bounded, local snapshot data. Never import the clip paths,
//! previous wording, task identifiers or audio of an undo step.
use super::*;
use std::{cmp::Reverse, collections::BTreeSet, io::Read, time::SystemTime};

/// One representative caption per template, STM set and canvas ratio.
pub struct CaptionSample {
    /// Template identifier.
    pub template: String,
    /// Sorted STM identifiers of the snapshot.
    pub variant: String,
    /// Orientation for the catalogue.
    pub layout: String,
    /// Project containing only a synthetic phrase styled by the snapshot.
    pub document: Document<Model>,
    /// Native converter mapping.
    pub record: Value,
}

fn code<'a>(v: &'a Value, prefix: &str) -> Option<&'a str> {
    let s = v.as_str()?;
    let n = s.strip_prefix(prefix)?;
    (!n.is_empty() && n.len() <= 16 && n.bytes().all(|b| b.is_ascii_digit())).then_some(s)
}

fn extract(t: &Value) -> Option<CaptionSample> {
    let template = code(&t["formulaModel"]["identifier"], "SEC")?.to_owned();
    let w = t["size"]["width"].as_f64()?;
    let h = t["size"]["height"].as_f64()?;
    let layout = if w < h {
        "9:16"
    } else if w == h {
        "1:1"
    } else {
        "16:9"
    }
    .to_owned();
    let mut variants = BTreeSet::new();
    let mut counts = BTreeMap::new();
    let mut candidate = BTreeMap::new();
    for b in t["bubbles"].as_array()?.iter().take(10000) {
        if b["type"] != 9 || b["clipEnabled"] == false || b["isBubbleShow"] == false {
            continue;
        }
        let Some(id) = code(&b["subtitleFormula"]["formulaID"], "STM") else {
            continue;
        };
        let Some(piece) = b
            .pointer("/bubbleFormula/textPieceFormulas")
            .and_then(Value::as_array)
            .and_then(|pieces| {
                pieces
                    .iter()
                    .find(|p| p.is_object() && p["isVisible"] != false)
            })
        else {
            continue;
        };
        variants.insert(id);
        *counts.entry(id).or_insert(0_usize) += 1;
        candidate.entry(id).or_insert((b, piece));
    }
    let primary = counts.into_iter().max_by_key(|(_, n)| *n)?.0;
    let (bubble, piece) = candidate[primary];
    let variant = variants.into_iter().collect::<Vec<_>>().join("+");
    let mut style = json!({"text":"山海之间 · 字幕预览"});
    for key in [
        "fontID",
        "textColor",
        "textAlpha",
        "textAlignment",
        "textLineSpacing",
        "textWordSpacing",
        "isBold",
        "isItalic",
        "isUnderLine",
        "showGlow",
        "glowColor",
        "showShadow",
        "shadowColor",
        "shadowAlpha",
        "showStroke",
        "strokeColor",
        "strokeWidth",
        "showTextColorBackground",
        "textBackgroundColor",
        "backgroundCornerRadius",
    ] {
        if let Some(v) = piece.get(key).filter(|v| {
            v.is_number() || v.is_boolean() || v.as_str().is_some_and(|s| s.len() <= 128)
        }) {
            style[key] = v.clone();
        }
    }
    let draft = json!({"format":"actionstudio.kpfTimeline","type":"kpfTimelineDraft","schemaVersion":2,
        "app":{"projectMaterials":[]},"timeline":{"timelineVersion":3,"size":{"width":w,"height":h},
        "bubbles":[{"itemId":"preview","type":9,"materialID":bubble["materialID"].as_u64(),
        "startTime":0,"endTime":3000,"subtitleFormula":{"formulaID":primary},
        "bubbleFormula":{"relativeCenterX":0.5,"relativeCenterY":0.7,
            "zoomScale":bubble["bubbleFormula"]["zoomScale"].as_f64().unwrap_or(1.0),
            "textPieceFormulas":[style]}}]}});
    let plan = concat_import::kaipai::plan_with_resources(
        &draft,
        |_| None,
        fonts::resolve,
        |_, _| None,
        &mut resources::Local::default(),
    )
    .ok()?;
    Some(CaptionSample {
        template,
        variant,
        layout,
        document: plan.document,
        record: plan.report["objects"].get(0)?.clone(),
    })
}

fn read(path: &Path, compressed: bool) -> Option<Value> {
    let file = fs::File::open(path).ok()?;
    let input = file.take(16 * 1024 * 1024);
    let data: Box<dyn Read> = if compressed {
        Box::new(flate2::read::GzDecoder::new(input))
    } else {
        Box::new(input)
    };
    let mut bytes = vec![];
    data.take(16 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > 16 * 1024 * 1024 {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

fn directories(dir: &Path, truncated: &mut bool) -> Vec<PathBuf> {
    let Ok(mut entries) = fs::read_dir(dir) else {
        return vec![];
    };
    let mut dirs: Vec<_> = entries
        .by_ref()
        .take(1024)
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|e| e.path())
        .collect();
    *truncated |= entries.next().is_some();
    dirs.sort_unstable();
    dirs
}

type Snapshot = (Reverse<Option<SystemTime>>, PathBuf, bool);

fn latest(root: &Path) -> BTreeSet<Snapshot> {
    // Metadata enumeration and actual JSON reads have separate budgets.
    // A path breaks timestamp ties independently of read_dir order.
    let mut paths = BTreeSet::new();
    let mut retain = |meta: fs::Metadata, path: PathBuf, compressed: bool| {
        paths.insert((Reverse(meta.modified().ok()), path, compressed));
        if paths.len() > 128 {
            paths.pop_last();
        }
    };
    let mut truncated = false;
    let mut remaining = 65_536;
    for dir in directories(&root.join("Cache/Temp/UndoRedo"), &mut truncated) {
        if remaining == 0 {
            truncated = true;
            break;
        }
        let dir = dir.join("undo");
        if !dir.canonicalize().is_ok_and(|p| p.starts_with(root)) {
            continue;
        }
        let Ok(mut entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.by_ref().take(remaining.min(4096)) {
            remaining -= 1;
            let Ok(e) = entry else { continue };
            if e.file_name().to_string_lossy().ends_with(".undo.json.gz")
                && let Ok(meta) = e.metadata()
                && meta.is_file()
            {
                retain(meta, e.path(), true);
            }
        }
        truncated |= entries.next().is_some();
    }
    for dir in directories(&root.join("Drafts"), &mut truncated) {
        let path = dir.join("draft");
        if let Ok(meta) = path.symlink_metadata()
            && meta.is_file()
        {
            retain(meta, path, false);
        }
    }
    if truncated {
        log::warn!("KaiPai history scan budget exhausted, recent captions may be missing");
    }
    paths
}

/// Inspect the latest local undo states and the currently saved drafts.
pub fn captions() -> Vec<CaptionSample> {
    let Some(root) = fonts::roots().find_map(|p| {
        p.ancestors()
            .nth(3)
            .filter(|r| r.join("Drafts").is_dir())?
            .canonicalize()
            .ok()
    }) else {
        return vec![];
    };
    let mut samples = BTreeMap::new();
    for (_, path, compressed) in latest(&root) {
        if path.canonicalize().is_ok_and(|p| p.starts_with(&root))
            && let Some(v) = read(&path, compressed)
            && let Some(s) = extract(&v["timeline"])
        {
            samples
                .entry(format!("{}:{}:{}", s.template, s.layout, s.variant))
                .or_insert(s);
        }
    }
    samples.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_scans_beyond_old_directory_caps_and_breaks_ties_by_path() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let undo = root.join("Cache/Temp/UndoRedo/project/undo");
        fs::create_dir_all(&undo).unwrap();
        let create = |path: &Path, newest: bool| {
            let time = SystemTime::UNIX_EPOCH
                + std::time::Duration::from_secs(if newest {
                    1_700_000_120
                } else {
                    1_700_000_060
                });
            fs::File::create(path).unwrap().set_modified(time).unwrap();
        };
        for i in 0..65 {
            let draft = root.join(format!("Drafts/{i:03}/draft"));
            fs::create_dir_all(draft.parent().unwrap()).unwrap();
            create(&draft, i == 64);
        }
        for i in 0..513 {
            create(&undo.join(format!("{i:03}.undo.json.gz")), i == 512);
        }
        let paths: Vec<_> = latest(&root).into_iter().map(|(_, path, _)| path).collect();
        assert_eq!(paths.len(), 128);
        assert_eq!(paths[0], undo.join("512.undo.json.gz"));
        assert_eq!(paths[1], root.join("Drafts/064/draft"));
        assert_eq!(paths[2], undo.join("000.undo.json.gz"));
        assert_eq!(paths[127], undo.join("125.undo.json.gz"));
    }

    #[test]
    fn sample_uses_only_style() {
        let t = json!({"formulaModel":{"identifier":"SEC1234"},"size":{"width":1080,"height":1920},
            "bubbles":[{"type":9,"materialID":0,"subtitleFormula":{"formulaID":"STM9876"},
            "bubbleFormula":{"textPieceFormulas":[{"isVisible":false},{"text":"private-word","textColor":"#ffff00ff","fontID":"0"}]}}]});
        let sample = extract(&t).unwrap();
        let saved = concat_doc::file::write(&sample.document);
        assert!(!saved.contains("private-word"));
        assert!(saved.contains("字幕预览"));
    }
}
