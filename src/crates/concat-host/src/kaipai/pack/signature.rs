// SPDX-License-Identifier: AGPL-3.0-or-later
//! Bind a result to the native records that produced it. The materialized
//! recipe already includes selected presets and aligned auxiliary sounds.
use super::*;
use std::{
    collections::BTreeSet,
    io::{Read, Seek, SeekFrom},
};

pub(super) fn version(
    doc: &Document<Model>,
    from: SequenceId,
    locked: &HashSet<LaneId>,
    recipe: &Recipe,
    exact: bool,
    family: usize,
) -> Result<String> {
    let mut hash = Sha256::new();
    let mut paths = BTreeSet::new();
    timeline(&mut hash, doc, from, Some(locked), &mut paths)?;
    timeline(&mut hash, &recipe.doc, recipe.seq, None, &mut paths)?;
    // asset() prefers an already imported path, including auxiliary audio.
    // Only open existing project references or files resolved by material().
    let in_bin: HashSet<_> = doc.media.iter().map(|(_, m)| m.path.as_str()).collect();
    for id in rows(&recipe.doc, recipe.seq).flat_map(|(_, item)| item.media()) {
        let m = recipe.doc.media.get(id).ok_or("Missing media")?;
        if in_bin.contains(m.path.as_str()) {
            paths.insert(PathBuf::from(&m.path));
        }
    }
    let accent = recipe.accent.map(|c| [c.r, c.g, c.b, c.a]);
    hash.update(serde_json::to_vec(&(
        exact,
        family,
        &recipe.roles,
        &recipe.camera_peaks,
        recipe.highlights,
        recipe.anchors,
        accent,
        &recipe.manifest,
    ))?);
    for font in &recipe.doc.fonts {
        let resolved = font_source(font, &doc.fonts);
        hash.update(serde_json::to_vec(&(&font.family, &font.path, &resolved))?);
        paths.extend(resolved);
    }
    for path in paths {
        hash.update(serde_json::to_vec(&path)?);
        if !path.is_absolute()
            || path.to_string_lossy().starts_with(r"\\")
            || path.to_string_lossy().starts_with("//")
            || !path.is_file()
        {
            hash.update(b"offline");
            continue;
        }
        let Ok(mut file) = fs::File::open(path) else {
            hash.update(b"offline");
            continue;
        };
        let mut digest = Sha256::new();
        // Sample larger media to avoid reading an entire movie on every switch.
        let meta = file.metadata()?;
        const LIMIT: u64 = 512 * 1024;
        const BLOCK: u64 = 16 * 1024;
        digest.update(meta.len().to_le_bytes());
        if meta.len() <= LIMIT {
            std::io::copy(&mut file.take(LIMIT), &mut digest)?;
        } else {
            digest.update(serde_json::to_vec(&meta.modified().ok())?);
            for offset in [0, (meta.len() - BLOCK) / 2, meta.len() - BLOCK] {
                file.seek(SeekFrom::Start(offset))?;
                std::io::copy(&mut (&mut file).take(BLOCK), &mut digest)?;
            }
        }
        hash.update(digest.finalize());
    }
    Ok(format!("p10:{:x}", hash.finalize()))
}

fn timeline(
    hash: &mut Sha256,
    doc: &Document<Model>,
    seq: SequenceId,
    locks: Option<&HashSet<LaneId>>,
    paths: &mut BTreeSet<PathBuf>,
) -> Result<()> {
    // Use the document's stable on-disk spelling. Exclude tabs, the mint,
    // bin-only media and other sequences, including hand-edited results.
    use concat_doc::TypedId;
    let record = |id| -> Result<serde_json::Value> {
        let text = concat_doc::file::write_row(doc, id).ok_or("Missing native record")?;
        // Keep the canonical JSON key ordering used by existing version bindings.
        Ok(serde_json::from_str(&text)?)
    };
    hash.update(serde_json::to_vec(&(seq.to_string(), record(seq.any())?))?);
    for (lane, _) in doc.lanes.index().of(seq) {
        hash.update(serde_json::to_vec(&(
            lane.to_string(),
            record(lane.any())?,
            locks.is_some_and(|s| s.contains(&lane)),
        ))?);
    }
    let mut media = BTreeSet::new();
    media.extend(
        doc.sequences
            .get(seq)
            .ok_or("Missing timeline")?
            .background
            .media(),
    );
    for (item_id, item) in rows(doc, seq) {
        hash.update(serde_json::to_vec(&(
            item_id.to_string(),
            record(item_id.any())?,
        ))?);
        media.extend(item.media());
        if locks.is_some()
            && let Content::Title(t) = &item.content
            && let Some(f) = doc.fonts.iter().find(|f| f.family == t.font_family)
        {
            paths.insert(PathBuf::from(&f.path));
        }
    }
    for mid in media {
        hash.update(serde_json::to_vec(&(mid.to_string(), record(mid.any())?))?);
        let m = doc.media.get(mid).ok_or("Missing media")?;
        if locks.is_some() {
            paths.insert(PathBuf::from(&m.path));
        } else {
            paths.extend(super::super::material(&m.path, "Packages"));
        }
    }
    Ok(())
}
