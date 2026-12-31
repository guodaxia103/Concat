// SPDX-License-Identifier: AGPL-3.0-or-later

//! Local resources for picture overlays. No vendor scripts or downloads.
use crate::cutout::Cutouts;
use concat_core::time::{FrameRate, Rational};
use concat_media::{DecodeOptions, Decoder, FrameSource};
use concat_vision::{MASK_RATE, MaskStore, Segmenter, mask_dir};
use std::path::Path;

pub(super) fn resolve(id: u64, path: &str) -> Option<String> {
    for fonts in super::fonts::roots() {
        let root = fonts.with_file_name("Packages");
        let Ok(base) = root.canonicalize() else {
            continue;
        };
        let folder = root.join(id.to_string());
        for package in super::fonts::packages(&folder) {
            let file = package.join(path);
            if file.is_file() && file.canonicalize().is_ok_and(|p| p.starts_with(&base)) {
                return file.to_str().map(str::to_owned);
            }
        }
    }
    None
}

const STEP_MS: u64 = 1000 / MASK_RATE as u64;

// Charge grid points and decoder starts across all sources before running
// inference. Adjacent windows share a boundary and repeated takes share masks.
struct Prefill {
    frames: usize,
    runs: usize,
}

impl Prefill {
    fn reserve(
        &mut self,
        store: &MaskStore,
        ranges: &mut [(f64, f64)],
    ) -> Result<Vec<u64>, String> {
        ranges.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let mut wanted = Vec::new();
        let mut until = 0_f64;
        for &(from, to) in ranges.iter() {
            if to <= until {
                continue;
            }
            let start = from.max(until);
            // Bound the temporary vector allocated by MaskStore::missing.
            if to - start > 600. {
                return Err("Portrait window exceeds local analysis limit".into());
            }
            for at in store.missing(start, to) {
                // missing() rounds the first millisecond down and the last
                // up. A sub-ms boundary can repeat two grid points.
                if wanted.last().is_some_and(|&last| at <= last) {
                    continue;
                }
                self.frames = self
                    .frames
                    .checked_sub(1)
                    .ok_or("Portrait frame budget exceeded")?;
                if wanted.last().is_none_or(|&last| at - last != STEP_MS) {
                    self.runs = self
                        .runs
                        .checked_sub(1)
                        .ok_or("Portrait decoder budget exceeded")?;
                }
                wanted.push(at);
            }
            until = to;
        }
        Ok(wanted)
    }
}

// Pre-fill the native, project-local store with the bundled model. An
// imported foreground should already work on the first offline preview.
pub(super) fn masks(project: &Path, doc: &concat_doc::model::Model) -> Result<usize, String> {
    if !doc
        .items
        .iter()
        .any(|(_, item)| item.picture.cutout.is_some())
    {
        return Ok(0);
    }
    let requests = Cutouts::requests(doc, project);
    if requests.is_empty() {
        return Ok(0);
    }
    let model = Segmenter::selfie()?;
    let mut budget = Prefill {
        frames: 600 * MASK_RATE as usize + 1,
        runs: 128,
    };
    let mut queued = Vec::new();
    for (_, mut req) in requests {
        if !Path::new(&req.media_path).is_file() {
            continue;
        }
        let mut store = MaskStore::open(&mask_dir(project, &req.media_path, &req.subject));
        store.set_model(model.name())?;
        let wanted = budget.reserve(&store, &mut req.ranges)?;
        if !wanted.is_empty() {
            queued.push((req.media_path, req.media_size, store, wanted));
        }
    }
    let mut count = 0;
    for (path, size, mut store, wanted) in queued {
        let (w, h) = model.input_size(size.0, size.1);
        let mut rest = wanted.as_slice();
        while let Some(&at) = rest.first() {
            let n = rest
                .windows(2)
                .position(|w| w[1] - w[0] != STEP_MS)
                .map_or(rest.len(), |i| i + 1);
            let (run, next) = rest.split_at(n);
            rest = next;
            let opts = DecodeOptions::default()
                .starting_at(Rational::new(at as i64, 1000))
                .scaled_to(w, h)
                .at_rate(FrameRate::new(Rational::new(i64::from(MASK_RATE), 1)))
                .limited_to(n as u64);
            let mut decoder = Decoder::open(&path, &opts).map_err(|e| e.to_string())?;
            model.begin();
            for &ms in run {
                let Some(frame) = decoder.next_frame().map_err(|e| e.to_string())? else {
                    break;
                };
                let mut mask = model.mask(&frame)?;
                // Suppress low-confidence halos without cutting away the
                // partially transparent boundary around fine hair.
                for byte in mask.bytes_mut() {
                    let x = ((*byte as f32 - 10.) / 235.).clamp(0., 1.);
                    *byte = (255. * x * x * (3. - 2. * x)).round() as u8;
                }
                store.put(ms, &mask)?;
                count += 1;
            }
        }
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefill_unions_replays_and_limits_frames_and_decoder_starts_across_sources() {
        let dir = tempfile::tempdir().unwrap();
        let store = MaskStore::open(dir.path());
        let mut budget = Prefill { frames: 5, runs: 2 };
        let mut ranges = [(0.1999, 0.2), (0., 0.1), (0., 0.1999)];
        assert_eq!(budget.reserve(&store, &mut ranges).unwrap(), [0, 100, 200]);
        assert_eq!(budget.reserve(&store, &mut [(0., 0.1)]).unwrap(), [0, 100]);
        assert!(
            budget
                .reserve(&store, &mut [(0., 0.1)])
                .unwrap_err()
                .contains("frame")
        );
        let mut budget = Prefill { frames: 8, runs: 1 };
        assert!(
            budget
                .reserve(&store, &mut [(0., 0.1), (1., 1.1)])
                .unwrap_err()
                .contains("decoder")
        );
        assert!(budget.reserve(&store, &mut [(0., 601.)]).is_err());
    }
}
