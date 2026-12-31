// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Concat contributors

//! Kaldi-style 80-bin log mel, then stack seven frames with a six-frame hop.
use realfft::RealFftPlanner;
use std::f32::consts::TAU;

const MEL: usize = 80;
const FRAME: usize = 400;
const FFT: usize = 512;
pub(super) const WIDTH: usize = MEL * 7;

pub(super) fn extract(pcm: &[f32], mean: &[f32], scale: &[f32]) -> Result<Vec<f32>, String> {
    if mean.len() != WIDTH || scale.len() != WIDTH || pcm.len() < FRAME {
        return Err("SenseVoice: invalid normalization parameters or audio length".into());
    }
    let mel = |hz: f32| (1. + hz / 700.).ln();
    let step = (mel(8000.) - mel(20.)) / (MEL + 1) as f32;
    let mut filters = vec![Vec::new(); MEL];
    for bin in 0..FFT / 2 {
        let pos = (mel(bin as f32 * 16000. / FFT as f32) - mel(20.)) / step;
        for (i, filter) in filters.iter_mut().enumerate() {
            let weight = 1. - (pos - (i + 1) as f32).abs();
            if weight > 0. {
                filter.push((bin, weight));
            }
        }
    }
    let window: [f32; FRAME] =
        std::array::from_fn(|i| 0.54 - 0.46 * (TAU * i as f32 / (FRAME - 1) as f32).cos());
    static PLAN: std::sync::LazyLock<std::sync::Arc<dyn realfft::RealToComplex<f32>>> =
        std::sync::LazyLock::new(|| RealFftPlanner::new().plan_fft_forward(FFT));
    let fft = &*PLAN;
    let mut input = fft.make_input_vec();
    let mut spectrum = fft.make_output_vec();
    let mut scratch = fft.make_scratch_vec();
    let mut power = [0f32; FFT / 2];
    let mut frames = Vec::with_capacity(pcm.len() / 160);
    for samples in pcm.windows(FRAME).step_by(160) {
        let dc = samples.iter().sum::<f32>() / FRAME as f32;
        let mut prev = samples[0] - dc;
        for i in 0..FRAME {
            let x = samples[i] - dc;
            input[i] = (x - 0.97 * prev) * 32768. * window[i];
            prev = x;
        }
        input[FRAME..].fill(0.);
        fft.process_with_scratch(&mut input, &mut spectrum, &mut scratch)
            .map_err(|e| e.to_string())?;
        for (p, c) in power.iter_mut().zip(&spectrum) {
            *p = c.norm_sqr();
        }
        let mut bins = [0f32; MEL];
        for (bin, filter) in bins.iter_mut().zip(&filters) {
            *bin = filter
                .iter()
                .map(|&(i, w)| power[i] * w)
                .sum::<f32>()
                .max(f32::EPSILON)
                .ln();
        }
        frames.push(bins);
    }
    let mut out = Vec::with_capacity(frames.len().div_ceil(6) * WIDTH);
    for center in (0..frames.len()).step_by(6) {
        for k in 0..7 {
            let idx = (center + k).saturating_sub(3).min(frames.len() - 1);
            for (i, &value) in frames[idx].iter().enumerate() {
                let j = k * MEL + i;
                out.push((value + mean[j]) * scale[j]);
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn silent_frames_are_finite_and_center_padded() {
        let x = extract(&[0.; 16000], &[0.; WIDTH], &[1.; WIDTH]).unwrap();
        assert_eq!(x.len(), 17 * WIDTH);
        assert!(x.iter().all(|v| v.is_finite() && *v == x[0]));
    }
}
