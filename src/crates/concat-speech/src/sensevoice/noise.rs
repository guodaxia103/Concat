// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Concat contributors

//! Temporary noise suppression for a failed voice detector only. A gap in
//! this signal must never stand in for a check of the original recording.
use realfft::RealFftPlanner;
use std::f32::consts::PI;
use std::sync::atomic::{AtomicBool, Ordering};

/// Estimate a stationary floor in each frequency bin, then overlap-add
/// 32 ms frames at the original 16 kHz clock. Bound the estimation pass
/// independently of clip length.
pub fn suppress_floor_for_vad(samples: &[f32], cancel: &AtomicBool) -> Option<Vec<f32>> {
    const N: usize = 512;
    const HOP: usize = N / 2;
    if samples.len() < 16000 || !samples.iter().all(|x| x.is_finite()) {
        return None;
    }
    let mut planner = RealFftPlanner::new();
    let fft = planner.plan_fft_forward(N);
    let ifft = planner.plan_fft_inverse(N);
    let mut buf = fft.make_input_vec();
    let mut bins = fft.make_output_vec();
    let mut scratch = fft.make_scratch_vec();
    let mut inverse = ifft.make_scratch_vec();
    let window: [f32; N] = std::array::from_fn(|i| (PI * i as f32 / N as f32).sin());
    let mut powers = vec![Vec::new(); bins.len()];
    let frames = samples.windows(N).step_by(HOP);
    let stride = frames.len().div_ceil(256);
    for frame in frames.clone().step_by(stride) {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        for i in 0..N {
            buf[i] = frame[i] * window[i];
        }
        fft.process_with_scratch(&mut buf, &mut bins, &mut scratch)
            .ok()?;
        for (values, bin) in powers.iter_mut().zip(&bins) {
            values.push(bin.norm_sqr());
        }
    }
    let floor: Vec<_> = powers
        .iter_mut()
        .map(|v| {
            let k = v.len() / 4;
            *v.select_nth_unstable_by(k, f32::total_cmp).1
        })
        .collect();
    let mut out = vec![0.; samples.len()];
    for (index, frame) in frames.enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        for i in 0..N {
            buf[i] = frame[i] * window[i];
        }
        fft.process_with_scratch(&mut buf, &mut bins, &mut scratch)
            .ok()?;
        // A lower quartile is below mean noise power. Keep a small
        // residual rather than introducing hard zeroes between syllables.
        for (bin, noise) in bins.iter_mut().zip(&floor) {
            *bin *= (1. - 6. * noise / bin.norm_sqr().max(1e-12)).max(0.04);
        }
        ifft.process_with_scratch(&mut bins, &mut buf, &mut inverse)
            .ok()?;
        for i in 0..N {
            out[index * HOP + i] += buf[i] * window[i] * (2. / N as f32);
        }
    }
    for x in &mut out {
        *x = x.clamp(-1., 1.);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reduces_a_motor_without_moving_a_brief_onset() {
        let mut signal: Vec<_> = (0..48000)
            .map(|i| 0.1 * (2. * PI * 92. * i as f32 / 16000.).sin())
            .collect();
        signal[24000] += 0.4;
        let stop = AtomicBool::new(false);
        let out = suppress_floor_for_vad(&signal, &stop).unwrap();
        assert_eq!(out.len(), signal.len());
        assert!(out[1024..16000].iter().all(|v| v.abs() < 0.02));
        assert!(out[24000] > 0.5);
        stop.store(true, Ordering::Relaxed);
        assert!(suppress_floor_for_vad(&signal, &stop).is_none());
    }
}
