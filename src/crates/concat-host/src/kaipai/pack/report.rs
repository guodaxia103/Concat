// SPDX-License-Identifier: AGPL-3.0-or-later
//! Tie an import report to the published snapshot before applying its roles.
use super::*;
use serde_json::Value;

pub(crate) fn bind_project(
    report: &mut Value,
    doc: &Document<Model>,
    bytes: &[u8],
) -> std::result::Result<(), String> {
    let seq = doc.view.showing.ok_or("Missing import timeline")?;
    report["projectSequence"] = Value::String(seq.to_string());
    report["projectSha256"] = Value::String(format!("{:x}", Sha256::digest(bytes)));
    Ok(())
}

pub(super) fn roles(
    report: &Value,
    project: &[u8],
    doc: &Model,
    seq: SequenceId,
) -> Result<BTreeMap<String, String>> {
    match (report.get("projectSequence"), report.get("projectSha256")) {
        (Some(id), Some(hash))
            if id == &seq.to_string() && hash == &format!("{:x}", Sha256::digest(project)) => {}
        // Pre-binding imports have no trustworthy way to select among tabs.
        (None, None) if doc.sequences.len() == 1 => {}
        _ => return Err("Import report does not match the published project".into()),
    }
    let mut items: BTreeMap<_, _> = rows(doc, seq)
        .map(|(id, item)| (id.to_string(), item))
        .collect();
    let lanes: BTreeMap<_, _> = doc
        .lanes
        .index()
        .of(seq)
        .enumerate()
        .map(|(i, (lane, _))| (lane, i))
        .collect();
    let mut roles = BTreeMap::new();
    for record in report["objects"].as_array().ok_or("Missing mapping")? {
        let kind = record["kind"]
            .as_str()
            .filter(|k| !k.trim().is_empty())
            .ok_or("Missing template role")?;
        let kind = if kind == "sentence" { "caption" } else { kind };
        for row in record["items"].as_array().ok_or("Missing role items")? {
            let id = row["id"].as_str().ok_or("Missing item id")?;
            let item = items.remove(id).ok_or("Unknown or repeated role item")?;
            let matches = match kind {
                "caption" => doc.is_caption(item),
                "title" | "label" | "emphasis" => {
                    matches!(item.content, Content::Title(_)) && !doc.is_caption(item)
                }
                "video" | "audio" => matches!(&item.content, Content::Media(c)
                    if doc.media.get(c.media).is_some_and(|m|
                        if kind == "audio" { m.kind == MediaKind::Audio }
                        else { matches!(m.kind, MediaKind::Video | MediaKind::Image) })),
                _ => !doc.is_caption(item),
            };
            let wrong_time = |key: &str, tick: Option<Tick>| {
                row.get(key).is_some_and(|v| {
                    v.as_i64()
                        .and_then(TickDur::from_millis)
                        .map(|d| Tick::ZERO + d)
                        != tick
                })
            };
            if !matches
                || row
                    .get("lane")
                    .is_some_and(|v| v.as_u64() != Some(lanes[&item.lane] as u64))
                || wrong_time("startMs", Some(item.start))
                || wrong_time("endMs", item.end())
            {
                return Err("Role disagrees with the native item".into());
            }
            roles.insert(id.into(), kind.into());
        }
    }
    if !items.is_empty() {
        return Err("Unmapped template items".into());
    }
    Ok(roles)
}

/// Only movements the importer actually applied to a mapped video count.
/// A picture window or matte is not a request to zoom the subject.
pub(super) fn camera_peaks(report: &Value) -> Vec<f64> {
    let Some(objects) = report["objects"].as_array() else {
        return vec![];
    };
    objects
        .iter()
        .filter_map(|record| {
            if record["kind"] != "scenes"
                || !record["appliedTo"].as_array()?.iter().any(|id| {
                    id.as_u64()
                        .and_then(|n| usize::try_from(n).ok())
                        .and_then(|n| objects.get(n))
                        .is_some_and(|obj| {
                            obj["kind"] == "video"
                                && obj["items"].as_array().is_some_and(|i| !i.is_empty())
                        })
                })
            {
                return None;
            }
            match record["status"].as_str()? {
                "scale-up" => Some(1.09),
                "scale-down" => Some(0.85),
                _ => None,
            }
        })
        .collect()
}
