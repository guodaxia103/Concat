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
        for package in super::fonts::children(&folder) {
            let file = package.join(path);
            if file.is_file() && file.canonicalize().is_ok_and(|p| p.starts_with(&base)) {
                return file.to_str().map(str::to_owned);
            }
        }
    }
    None
}

// Pre-fill the native, project-local store with the bundled model. An
// imported foreground should already work on the first offline preview.
pub(super) fn masks(project: &Path, doc: &concat_doc::model::Model) -> Result<usize, String> {
    let requests = Cutouts::requests(doc, project);
    if requests.is_empty() {
        return Ok(0);
    }
    let model = Segmenter::selfie()?;
    let step = 1000 / u64::from(MASK_RATE);
    let mut count = 0;
    for (_, req) in requests {
        if !Path::new(&req.media_path).is_file() {
            continue;
        }
        let mut store = MaskStore::open(&mask_dir(project, &req.media_path, &req.subject));
        let (w, h) = model.input_size(req.media_size.0, req.media_size.1);
        store.set_model(model.name())?;
        for &(a, b) in &req.ranges {
            if b - a > 600. {
                return Err("Portrait window exceeds local analysis limit".into());
            }
            let wanted = store.missing(a, b);
            let mut rest = wanted.as_slice();
            while let Some(&at) = rest.first() {
                let n = rest
                    .windows(2)
                    .position(|w| w[1] - w[0] != step)
                    .map_or(rest.len(), |i| i + 1);
                let (run, next) = rest.split_at(n);
                rest = next;
                let opts = DecodeOptions::default()
                    .starting_at(Rational::new(at as i64, 1000))
                    .scaled_to(w, h)
                    .at_rate(FrameRate::new(Rational::new(i64::from(MASK_RATE), 1)))
                    .limited_to(n as u64);
                let mut decoder =
                    Decoder::open(&req.media_path, &opts).map_err(|e| e.to_string())?;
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
    }
    Ok(count)
}
