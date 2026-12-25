// SPDX-License-Identifier: AGPL-3.0-or-later
//! Preserve speech anchors when two lines share time. Only relocate labels
//! whose saved recipe explicitly delegates placement to the editor.
use super::*;

pub(super) fn arrange(entries: &mut [Placement], audit: &mut Audit) -> Result<(), String> {
    let mut sorted: Vec<_> = entries
        .iter()
        .enumerate()
        .filter(|(_, p)| matches!(p.content, Content::Title(_)))
        .map(|(i, p)| (p.start, i))
        .collect();
    sorted.sort_unstable();
    let mut live: Vec<usize> = Vec::new();
    for (_, i) in sorted {
        live.retain(|j| entries[*j].end > entries[i].start);
        if live.len() >= 512 {
            return Err("Too many simultaneous titles".into());
        }
        let (x, y) = (
            entries[i].look.picture.offset_x.value,
            entries[i].look.picture.offset_y.value,
        );
        if audit.records[entries[i].record]["autoPosition"] == true
            && entries[i].group == Group::Title
        {
            let free = |pos: f64| {
                live.iter().all(|&j| {
                    let a = &entries[j];
                    a.group != Group::Title
                        || (x - a.look.picture.offset_x.value).abs() > 0.12
                        || (pos - a.look.picture.offset_y.value).abs() > 0.098
                })
            };
            if let Some(pos) = (0..8)
                .flat_map(|n| [y + 0.11 * n as f64, y - 0.11 * n as f64])
                .find(|p| p.abs() <= 0.43 && free(*p))
            {
                let pic = &mut entries[i].look.picture;
                pic.offset_y.value = pos;
                for k in &mut pic.offset_y.keys {
                    k.value += pos - y;
                }
            }
        }
        if entries[i].group == Group::Caption {
            for &j in &live {
                let other = &entries[j];
                let gap = (other.look.picture.offset_y.value - y).abs();
                if other.group != Group::Caption
                    || gap < 0.01
                    || gap > 0.23
                    || (other.look.picture.offset_x.value - x).abs() > 0.15
                {
                    continue;
                }
                let heights = [i, j].map(|idx| match &entries[idx].content {
                    Content::Title(t) => t.font_size,
                    _ => 0.,
                });
                let factor = (1.78 * gap / (heights[0] + heights[1])).clamp(0.32, 1.);
                if factor < 1. {
                    for idx in [i, j] {
                        if let Content::Title(t) = &mut entries[idx].content {
                            t.font_size = (t.font_size * factor).max(0.012);
                            t.tracking *= factor;
                            t.plate_padding_y *= factor;
                        }
                    }
                }
            }
        }
        live.push(i);
    }
    let mut next = BTreeMap::<usize, usize>::new();
    for p in entries {
        if let Content::Title(t) = &p.content {
            let idx = next.entry(p.record).or_default();
            let row = &mut audit.records[p.record]["pieces"][*idx];
            row["center"] = json!([
                p.look.picture.offset_x.value + 0.5,
                p.look.picture.offset_y.value + 0.5
            ]);
            row["size"] = json!(t.font_size);
            *idx += 1;
        }
    }
    Ok(())
}
