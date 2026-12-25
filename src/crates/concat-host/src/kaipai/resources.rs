// SPDX-License-Identifier: AGPL-3.0-or-later
//! Only read local numeric layout hints. No package code or external XML entities.
use concat_core::time::{FrameRate, Rational};
use concat_doc::model::Media;
use concat_import::kaipai::{LineMetric, Resources};
use concat_media::{DecodeOptions, Decoder, FrameSource};
use concat_vision::Faces;
use std::{collections::BTreeMap, io::Read};

#[derive(Default)]
pub(super) struct Local {
    metrics: BTreeMap<u64, Vec<LineMetric>>,
    faces: Option<Faces>,
    sampled: usize,
}

// This deliberately accepts only the numeric string subset written by
// the desktop publisher. Unknown encodings fall back to the saved geometry.
fn metrics(xml: &str) -> Option<Vec<LineMetric>> {
    let mut lines = Vec::new();
    let (_, block) = xml.split_once("<key>Lines</key>")?;
    let scalar = |s: &str| {
        s.trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite() && n.abs() < 8192.)
    };
    for line in block.split("<key>RefFontSize</key>").skip(1).take(33) {
        let size = scalar(
            line.trim_start()
                .strip_prefix("<string>")?
                .split_once("</string>")?
                .0,
        )?;
        let rect = line
            .split_once("<key>Rectangle</key>")?
            .1
            .trim_start()
            .strip_prefix("<string>")?
            .split_once("</string>")?
            .0;
        let values = rect
            .split(',')
            .take(5)
            .map(scalar)
            .collect::<Option<Vec<_>>>()?;
        let [x, y, w, h] = values.as_slice() else {
            return None;
        };
        if size <= 0. || *w <= 0. || *h <= 0. || lines.len() >= 32 {
            return None;
        }
        lines.push(LineMetric {
            size,
            center: [x + w / 2., y + h / 2.],
        });
    }
    Some(lines)
}

fn load(id: u64) -> Option<Vec<LineMetric>> {
    let path = super::visuals::resolve(id, "ar/configuration.plist")?;
    let mut xml = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(2_000_001)
        .read_to_string(&mut xml)
        .ok()?;
    if xml.len() > 2_000_000 {
        return None;
    }
    metrics(&xml)
}

impl Resources for Local {
    fn lines(&mut self, id: u64) -> Vec<LineMetric> {
        if self.metrics.len() >= 512 && !self.metrics.contains_key(&id) {
            return vec![];
        }
        self.metrics
            .entry(id)
            .or_insert_with(|| load(id).unwrap_or_default())
            .clone()
    }
    fn track(&mut self, media: &Media, from: i64, len: i64) -> Vec<(i64, f64, f64)> {
        if from < 0
            || !(1..=60000).contains(&len)
            || self.sampled >= 3000
            || !std::path::Path::new(&media.path).is_file()
        {
            return vec![];
        }
        let Some(size) = media.size else {
            return vec![];
        };
        let (w, h) = (size.width.get(), size.height.get());
        let scale = 384. / w.max(h) as f64;
        let n = (((len + 99) / 100) as usize).min(3000 - self.sampled);
        self.sampled += n;
        let opts = DecodeOptions::default()
            .starting_at(Rational::new(from, 1000))
            .scaled_to(
                ((w as f64 * scale).round() as u32).max(2),
                ((h as f64 * scale).round() as u32).max(2),
            )
            .at_rate(FrameRate::new(Rational::new(10, 1)))
            .limited_to(n as u64);
        let Ok(mut decoder) = Decoder::open(&media.path, &opts) else {
            return vec![];
        };
        if self.faces.is_none() {
            self.faces = Faces::new().ok();
        }
        let Some(detector) = &self.faces else {
            return vec![];
        };
        let mut samples = Vec::new();
        let mut prev: Option<(f64, f64)> = None;
        for i in 0..n {
            let Ok(Some(frame)) = decoder.next_frame() else {
                break;
            };
            let Ok(faces) = detector.find(&frame) else {
                break;
            };
            let Some((x, y)) = faces
                .iter()
                .filter(|f| f.sure >= 0.65)
                .map(|f| {
                    let [x, y, x2, y2] = f.bounds;
                    (f64::from(x + x2) * 0.5, f64::from(y + y2) * 0.5)
                })
                .find(|&(x, y)| prev.is_none_or(|(a, b)| (a - x).hypot(b - y) < 0.22))
            else {
                continue;
            };
            let (x, y) = prev.map_or((x, y), |(a, b)| (a * 0.55 + x * 0.45, b * 0.55 + y * 0.45));
            samples.push((i as i64 * 100, x, y));
            prev = Some((x, y));
        }
        samples
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layout_ignores_paths_and_rejects_invalid_dimensions() {
        let s = "<key>Lines</key><array><key>RefFontSize</key><string>80</string><key>Rectangle</key><string>20,-10,100,60</string></array>";
        assert_eq!(metrics(s).unwrap()[0].center, [70., 20.]);
        assert!(metrics(&s.replace("100", "NaN")).is_none());
        assert!(metrics(&s.replace("100", "-10")).is_none());
    }
}
