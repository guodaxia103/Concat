// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Concat contributors

//! Conservative second opinion on a *preselected* inter-sentence gap.
//! Neither a CTC blank nor a negative VAD result rules out a quieter speaker.
use realfft::RealFftPlanner;
use std::f32::consts::TAU;

/// Only steady backgrounds are eligible for automatic trimming. A low
/// rumble can conceal another voice even when the detector reports silence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Background {
    /// Stationary background compatible with a pause.
    Steady,
    /// Noise may mask another speaker. Require an explicit selection.
    Review,
}

/// Analyse a preselected gap, 16 kHz mono. No decision on ambiguous audio.
pub fn background_kind(samples: &[f32]) -> Option<Background> {
    const N: usize = 1024;
    if samples.len() < 4800 || !samples.iter().all(|v| v.is_finite()) {
        return None;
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
    let mut masked = true;
    let mut gust = true;
    let mut low_frames = 0;
    let mut bass = 0;
    let mut energy = 0.;
    let mut mid_min = f32::INFINITY;
    let mut mid_max = 0_f32;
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
            return None;
        }
        for (v, bin) in power.iter_mut().zip(&bins) {
            *v = bin.norm_sqr();
        }
        let sum = |range: std::ops::Range<usize>| power[range].iter().sum::<f32>();
        let peak = |range: std::ops::Range<usize>| power[range].iter().copied().fold(0., f32::max);
        let total = sum(0..power.len());
        if total < 1e-5 || !total.is_finite() {
            return None;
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
        let mid = sum(40..180);
        mid_min = mid_min.min(mid / total);
        mid_max = mid_max.max(mid / total);
        let balance = 10. * (mid / sum(200..400)).log10();
        let delta = balance - mean;
        mean += delta / count as f32;
        variance += delta * (balance - mean);
        energy += total;
        bass += usize::from(sum(1..24) > total * 0.3);
        masked &= high > 1e-4 && peak(40..128) < 0.28 * sum(40..128);
        // A gust can have very little treble. Require weak but measurable
        // broadband residuals in *every* frame. A burst of mid-band speech
        // rules out the gap even when the overall noise level never changes.
        low_frames += usize::from(sum(1..24) > 0.65 * total);
        gust &= (1e-7..1e-4).contains(&high)
            && sum(1..24) > 0.4 * total
            && (0.0001..0.04).contains(&(sum(40..256) / total));
        // Ordinary correlation can be high for wind alone. Recheck with
        // pre-emphasis, but never use this weaker test to authorize a cut.
        let mut periodicity = |emphasize: bool| -> Option<f32> {
            let band = if emphasize { 8..256 } else { 8..160 };
            for (i, bin) in bins.iter_mut().enumerate() {
                let weight = if emphasize { (i * i) as f32 } else { 1. };
                *bin = if band.contains(&i) {
                    power[i] * weight
                } else {
                    0.
                }
                .into();
            }
            inverse
                .process_with_scratch(&mut bins, &mut input, &mut inverse_scratch)
                .ok()?;
            // Lags of 50..200 samples correspond to pitches of 80..320 Hz.
            if input[0] <= 0. || !input[0].is_finite() {
                return None;
            }
            Some(input[50..200].iter().copied().fold(0., f32::max) / input[0])
        };
        diffuse = diffuse && periodicity(false)? < 0.46;
        if masked || gust {
            let strength = periodicity(true)?;
            masked &= strength < 0.34;
            gust &= strength < 0.46;
        }
    }
    if gust && low_frames * 5 >= count * 4 {
        return Some(Background::Review);
    }
    if dark * 3 >= count * 2 && tonal >= 6 {
        // A stable bass note can dominate even through a brief interjection.
        // A 9 dB rise in the 625–2812 Hz share overrides the majority vote.
        // Ignore leakage below the same residual floor as the dark-frame test.
        if mid_max >= 8. * mid_min.max(1.6e-6) {
            return Some(Background::Review);
        }
        return Some(Background::Steady);
    }
    if variance >= 1.4_f32.powi(2) * count as f32 || !variance.is_finite() {
        return None;
    }
    // Parseval for a one-sided spectrum and a Hann window (mean square 3/8).
    // High noise floors with substantial bass can bury very quiet speech.
    let loud = energy > count as f32 * (N * N) as f32 * (3. / 16.) * 0.001;
    if bass * 2 >= count && (loud || !diffuse) {
        return masked.then_some(Background::Review);
    }
    diffuse.then_some(Background::Steady)
}

/// Whether the gap passes the background check without individual review.
pub fn steady_background(samples: &[f32]) -> bool {
    background_kind(samples) == Some(Background::Steady)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gust_can_only_prompt_review_and_a_midband_voice_vetoes_it() {
        // Two low-pass stages with a changing gain to simulate wind.
        let (mut seed, mut lp, mut slow) = (734u32, 0., 0.);
        let mut gust: Vec<f32> = (0..9600)
            .map(|i| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                lp += 0.07 * (seed as f32 / u32::MAX as f32 - 0.5 - lp);
                slow += 0.07 * (lp - slow);
                slow * (1. + 0.4 * (i as f32 / 1800.).sin())
            })
            .collect();
        assert_eq!(background_kind(&gust), Some(Background::Review));
        for (i, v) in gust[3200..6400].iter_mut().enumerate() {
            *v += 0.012 * (TAU * 950. * i as f32 / 16000.).sin();
        }
        assert_eq!(background_kind(&gust), None);
    }

    #[test]
    fn rumble_alone_cannot_authorize_a_cut() {
        let mut seed = 888u32;
        let noise: Vec<_> = (0..10000)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                seed as f32 / u32::MAX as f32 - 0.5
            })
            .collect();
        let rumble: Vec<_> = noise
            .windows(46)
            .map(|w| w.iter().sum::<f32>() / 46.)
            .collect();
        assert_ne!(background_kind(&rumble), Some(Background::Steady));
        assert_eq!(background_kind(&[f32::NAN; 4800]), None);
    }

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
    fn a_short_midband_burst_under_a_dark_tail_requires_listening() {
        let tone: Vec<_> = (0..19200)
            .map(|i| {
                let t = TAU * i as f32 / 16000.;
                0.25 * (250. * t).sin() + 0.0001 * (6250. * t).sin()
            })
            .collect();
        assert!(steady_background(&tone));
        for (offset, length, level) in [(0, 960, 0.004), (8000, 2400, 0.008), (14400, 4800, 0.012)]
        {
            let mut samples = tone.clone();
            for (i, sample) in samples[offset..offset + length].iter_mut().enumerate() {
                *sample += level * (TAU * 950. * i as f32 / 16000.).sin();
            }
            assert_eq!(background_kind(&samples), Some(Background::Review));
        }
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
