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
        recipe.scenes,
        recipe.highlights,
        recipe.anchors,
        accent,
        &recipe.manifest,
    ))?);
    for font in &recipe.doc.fonts {
        let resolved = doc
            .fonts
            .iter()
            .find(|f| f.family == font.family)
            .map(|f| PathBuf::from(&f.path))
            .or_else(|| super::super::material(&font.path, "Fonts"));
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
        let mut file = fs::File::open(path)?;
        let mut digest = Sha256::new();
        // Planning runs on the UI thread. Sample larger media instead of
        // reading a whole movie every time the user switches versions.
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
    Ok(format!("p9:{:x}", hash.finalize()))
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
    let native: serde_json::Value = serde_json::from_str(&concat_doc::file::write(doc))?;
    let record = |table: &str, id: &str| {
        native[table]
            .get(id)
            .filter(|r| r.is_object())
            .ok_or("Missing native record")
    };
    let id = seq.to_string();
    hash.update(serde_json::to_vec(&(&id, record("sequences", &id)?))?);
    for (lane, _) in doc.lanes.index().of(seq) {
        let id = lane.to_string();
        hash.update(serde_json::to_vec(&(
            &id,
            record("lanes", &id)?,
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
        let id = item_id.to_string();
        hash.update(serde_json::to_vec(&(&id, record("items", &id)?))?);
        media.extend(item.media());
        if locks.is_some()
            && let Content::Title(t) = &item.content
            && let Some(f) = doc.fonts.iter().find(|f| f.family == t.font_family)
        {
            paths.insert(PathBuf::from(&f.path));
        }
    }
    for mid in media {
        let id = mid.to_string();
        hash.update(serde_json::to_vec(&(&id, record("media", &id)?))?);
        let m = doc.media.get(mid).ok_or("Missing media")?;
        if locks.is_some() {
            paths.insert(PathBuf::from(&m.path));
        } else {
            paths.extend(super::super::material(&m.path, "Packages"));
        }
    }
    Ok(())
}
