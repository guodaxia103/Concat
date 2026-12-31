// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Concat contributors

//! Conservative second opinion on a *preselected* inter-sentence gap.
//! Neither a CTC blank nor a negative VAD result rules out a quieter speaker.
use realfft::RealFftPlanner;
use std::f32::consts::TAU;

/// Accept only two narrow classes of background at 16 kHz mono. Ambiguous
/// mixtures, including most music, should be left in the recording.
pub fn steady_background(samples: &[f32]) -> bool {
    const N: usize = 1024;
    if samples.len() < 4800 || !samples.iter().all(|v| v.is_finite()) {
        return false;
    }
    let mut planner = RealFftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(N);
    let inverse = planner.plan_fft_inverse(N);
    let mut inverse_scratch = inverse.make_scratch_vec();
    let mut input = fft.make_input_vec();
    let mut bins = fft.make_output_vec();
    let mut scratch = fft.make_scratch_vec();
    let window: [f32; N] =
        std::array::from_fn(|i| 0.5 - 0.5 * (TAU * i as f32 / (N - 1) as f32).cos());
    let mut count = 0;
    let mut dark = 0;
    let mut tonal = 0;
    let mut stable = 0;
    let mut previous = None;
    let mut power = vec![0.; bins.len()];
    let mut diffuse = true;
    let (mut mean, mut variance) = (0., 0.);
    // 64 ms Hann windows, 20 ms hop. Each bin spans 15.625 Hz.
    for frame in samples.windows(N).step_by(320) {
        for i in 0..N {
            input[i] = frame[i] * window[i];
        }
        if fft
            .process_with_scratch(&mut input, &mut bins, &mut scratch)
            .is_err()
        {
            return false;
        }
        for (v, bin) in power.iter_mut().zip(&bins) {
            *v = bin.norm_sqr();
        }
        let sum = |range: std::ops::Range<usize>| power[range].iter().sum::<f32>();
        let peak = |range: std::ops::Range<usize>| power[range].iter().copied().fold(0., f32::max);
        let total = sum(0..power.len());
        if total < 1e-5 || !total.is_finite() {
            return false;
        }
        count += 1;
        // A sustained, low musical tail with almost no energy at 5.5–7.5 kHz.
        // Consonants or a new instrument attack normally lift this band.
        let high = sum(352..480) / total;
        dark += usize::from(high < 1.6e-6);
        let note = (8..128)
            .max_by(|&a, &b| power[a].total_cmp(&power[b]))
            .unwrap();
        if high > 1e-10 && high < 1.6e-6 && power[note] > 0.12 * total {
            stable = if previous == Some(note) {
                stable + 1
            } else {
                1
            };
            tonal = tonal.max(stable);
        } else {
            stable = 0;
        }
        previous = Some(note);
        // Broadband noise can swell. Reject narrow harmonics and changes in
        // spectral balance even when total volume stays nearly constant.
        diffuse &= high > 1e-4 && peak(40..128) < 0.22 * sum(40..128);
        let balance = 10. * (sum(40..180) / sum(200..400)).log10();
        let delta = balance - mean;
        mean += delta / count as f32;
        variance += delta * (balance - mean);
        if diffuse {
            // Autocorrelation in the voice band catches quiet voiced vowels
            // even when their energy is masked by low-frequency noise.
            for (i, bin) in bins.iter_mut().enumerate() {
                *bin = if (8..160).contains(&i) { power[i] } else { 0. }.into();
            }
            if inverse
                .process_with_scratch(&mut bins, &mut input, &mut inverse_scratch)
                .is_err()
            {
                return false;
            }
            // Lags of 50..200 samples correspond to pitches of 80..320 Hz.
            diffuse &= input[50..200].iter().all(|&r| r < 0.46 * input[0]);
        }
    }
    (diffuse && variance < 1.4_f32.powi(2) * count as f32) || (dark * 3 >= count * 2 && tonal >= 6)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tonal_tail_rejects_bright_attacks_and_band_limited_input() {
        let tone = |high: f32| {
            (0..9600)
                .map(|i| {
                    let t = TAU * i as f32 / 16000.;
                    0.25 * (250. * t).sin() + high * (6250. * t).sin()
                })
                .collect::<Vec<_>>()
        };
        assert!(steady_background(&tone(0.0001)));
        assert!(!steady_background(&tone(0.)));
        assert!(!steady_background(&tone(0.02)));
    }

    #[test]
    fn steady_noise_is_not_a_license_to_remove_a_buried_tonal_burst() {
        let mut seed = 123u32;
        let mut noise: Vec<_> = (0..9600)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                seed as f32 / u32::MAX as f32 - 0.5
            })
            .collect();
        assert!(steady_background(&noise));
        for (i, v) in noise[3200..6400].iter_mut().enumerate() {
            *v += 0.18 * (TAU * 850. * i as f32 / 16000.).sin();
        }
        assert!(!steady_background(&noise));
        assert!(!steady_background(&noise[..1000]));
        assert!(!steady_background(&[0.; 6400]));
    }
}
