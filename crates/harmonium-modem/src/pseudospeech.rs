//! PHY C: pseudo-speech — the candidate for channels that run ML noise suppression you cannot
//! turn off (Krisp on mobile, RNNoise-style denoisers, neural codecs).
//!
//! The OFDM PHY is a noise-like signal spread over 300 Hz–3.7 kHz. An ML denoiser is trained to
//! keep speech and delete everything else, so it deletes OFDM. This PHY does the opposite: it
//! *is* a voiced-speech spectrum — a pitch `f0` and its harmonics — so the denoiser classifies
//! it as speech and passes it. Data rides in the **differential phase** of each harmonic (M-PSK,
//! differential in time), which a denoiser's and codec's amplitude changes do not touch.
//!
//! It is the same machinery as [`crate::ofdm`] (chirp sync, a reference symbol, DQPSK-style
//! differential carriers, cyclic-prefix timing tracking) with two changes: the carriers sit on
//! integer multiples of a low `f0` instead of a contiguous band, and each carries up to 3 bits
//! (8-PSK). Measured offline (RNNoise + libopus): a 150 Hz / 8-harmonic / 3-bit layout passes
//! RNNoise at ~0 dB (the denoiser rates it 0.98 "speech") and clears Opus 24 kbps at a few-%
//! pre-FEC BER — where OFDM scores zero frames. See `docs/android/harmonium-on-android.md` §3.

use std::f32::consts::PI;
use std::sync::Arc;

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

use crate::Phy;
use crate::sync;

/// Seed for the reference symbol's phase pattern (not cryptographic; a known pattern).
const REF_SEED: u32 = 0x5053_4B21; // "PSK!"

/// Timing-slip search half-width, in samples (same role as OFDM's `MAX_SLIP`).
pub(crate) const MAX_SLIP: isize = 288;

/// A found timing offset is accepted only if its CP correlation beats the nominal by this much.
const SLIP_MARGIN: f32 = 0.8;

/// Pseudo-speech PHY parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PseudoSpeechParams {
    /// Body (post-CP) length in samples; FFT size. Bin spacing is `48000 / body_len` Hz.
    pub body_len: usize,
    /// Cyclic-prefix length in samples (timing guard).
    pub cp_len: usize,
    /// Fundamental, as an FFT-bin index: `f0 = f0_bin * 48000 / body_len` Hz.
    pub f0_bin: usize,
    /// Number of harmonics (carriers): bins `f0_bin, 2*f0_bin, ... n_harmonics*f0_bin`.
    pub n_harmonics: usize,
    /// Bits per harmonic per symbol (M-PSK, `M = 2^bits`). 1..=3.
    pub bits_per_harmonic: usize,
    /// Spectral tilt in dB/octave (harmonic `h` is scaled by `-tilt*log2(h)` dB). 0 = flat.
    pub tilt_db_per_oct: f32,
}

impl Default for PseudoSpeechParams {
    fn default() -> Self {
        // 24 ms symbol: body 960 (50 Hz bins) + CP 192. f0 = 3*50 = 150 Hz, 8 harmonics to
        // 1200 Hz, 3 bits/harmonic = 24 bits/symbol ≈ 1000 bps raw before FEC/sync overhead.
        Self {
            body_len: 960,
            cp_len: 192,
            f0_bin: 3,
            n_harmonics: 8,
            bits_per_harmonic: 3,
            tilt_db_per_oct: 0.0,
        }
    }
}

pub(crate) struct PseudoSpeech {
    params: PseudoSpeechParams,
    fft: Arc<dyn Fft<f32>>,
    ifft: Arc<dyn Fft<f32>>,
    sym_len: usize,
    pre_len: usize,
    bins: Vec<usize>,
    mags: Vec<f32>,
}

impl PseudoSpeech {
    pub(crate) fn new(params: PseudoSpeechParams) -> Self {
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(params.body_len);
        let ifft = planner.plan_fft_inverse(params.body_len);
        let bins: Vec<usize> = (1..=params.n_harmonics).map(|h| h * params.f0_bin).collect();
        let mags: Vec<f32> = (1..=params.n_harmonics)
            .map(|h| 10f32.powf(-params.tilt_db_per_oct * (h as f32).log2() / 20.0))
            .collect();
        Self {
            params,
            fft,
            ifft,
            sym_len: params.cp_len + params.body_len,
            pre_len: sync::CHIRP_LEN + sync::CHIRP_GAP,
            bins,
            mags,
        }
    }

    fn levels(&self) -> usize {
        1 << self.params.bits_per_harmonic
    }

    fn data_symbols(&self, coded_len: usize) -> usize {
        (coded_len * 8).div_ceil(self.params.n_harmonics * self.params.bits_per_harmonic)
    }

    fn reference_phases(&self) -> Vec<f32> {
        let mut state = REF_SEED;
        (0..self.params.n_harmonics)
            .map(|_| {
                state = xorshift32(state);
                (state as f32 / u32::MAX as f32) * 2.0 * PI
            })
            .collect()
    }

    /// The `bits_per_harmonic`-bit value for symbol `s`, harmonic `k` (frequency-first packing,
    /// MSB first — identical layout to the OFDM PHY so the framing above is PHY-agnostic).
    fn bits_at(&self, coded: &[u8], s: usize, k: usize, coded_bits: usize) -> u8 {
        let bpc = self.params.bits_per_harmonic;
        let start = s * self.params.n_harmonics * bpc + k * bpc;
        let mut val = 0u8;
        for p in 0..bpc {
            // MSB-first; bits past the payload are zero. Must shift the full `bpc` times so a
            // partial final symbol keeps its valid bits in the high slots, where demodulate
            // reads them back (MSB-first).
            let idx = start + p;
            let bit = if idx < coded_bits {
                (coded[idx / 8] >> (7 - (idx % 8))) & 1
            } else {
                0
            };
            val = (val << 1) | bit;
        }
        val
    }

    /// Gray-coded phase step for a `bits_per_harmonic`-bit symbol value.
    fn value_to_angle(&self, value: u8) -> f32 {
        let m = self.levels();
        let gray = (value ^ (value >> 1)) as usize % m;
        gray as f32 * 2.0 * PI / m as f32
    }

    /// Inverse of [`Self::value_to_angle`]: nearest constellation point → bits.
    fn angle_to_bits(&self, angle: f32) -> u8 {
        let m = self.levels();
        let step = 2.0 * PI / m as f32;
        let gray = (angle / step).round().rem_euclid(m as f32) as usize % m;
        // Inverse Gray code.
        let mut v = gray;
        let mut shift = v >> 1;
        while shift != 0 {
            v ^= shift;
            shift >>= 1;
        }
        v as u8
    }

    fn cp_metric(&self, frame: &[f32], pos: usize) -> f32 {
        let (cp, n) = (self.params.cp_len, self.params.body_len);
        if pos + n + cp > frame.len() {
            return f32::NEG_INFINITY;
        }
        let head = &frame[pos..pos + cp];
        let tail = &frame[pos + n..pos + n + cp];
        let (mut xy, mut xx, mut yy) = (0.0f32, 0.0f32, 0.0f32);
        for (&a, &b) in head.iter().zip(tail) {
            xy += a * b;
            xx += a * a;
            yy += b * b;
        }
        xy / ((xx * yy).sqrt() + 1e-12)
    }

    fn timing_offset(&self, frame: &[f32], nominal: isize) -> isize {
        let last = frame.len() as isize - self.sym_len as isize;
        let lo = (nominal - MAX_SLIP).max(0);
        let hi = (nominal + MAX_SLIP).min(last);
        if nominal < lo || nominal > hi {
            return nominal.clamp(0, last.max(0)) - nominal;
        }
        let here = self.cp_metric(frame, nominal as usize);
        let (mut best, mut best_m) = (nominal, here);
        for pos in lo..=hi {
            let m = self.cp_metric(frame, pos as usize);
            if m > best_m {
                (best, best_m) = (pos, m);
            }
        }
        if best_m > here + SLIP_MARGIN {
            best - nominal
        } else {
            0
        }
    }

    fn carriers_at(&self, frame: &[f32], pos: usize) -> Vec<Complex<f32>> {
        let p = &self.params;
        let start = pos + p.cp_len / 2;
        let mut buf: Vec<Complex<f32>> = frame[start..start + p.body_len]
            .iter()
            .map(|&x| Complex::new(x, 0.0))
            .collect();
        self.fft.process(&mut buf);
        self.bins.iter().map(|&b| buf[b]).collect()
    }

    fn synthesize_symbol(&self, phases: &[f32]) -> Vec<f32> {
        let p = &self.params;
        let n = p.body_len;
        let mut freq = vec![Complex::new(0.0, 0.0); n];
        for (k, &ph) in phases.iter().enumerate() {
            let bin = self.bins[k];
            let c = Complex::from_polar(self.mags[k], ph);
            freq[bin] = c;
            freq[n - bin] = c.conj();
        }
        self.ifft.process(&mut freq);

        let mut sym = vec![0.0f32; self.sym_len];
        for (i, c) in freq.iter().enumerate() {
            sym[p.cp_len + i] = c.re;
        }
        let cp = p.cp_len;
        let (head, tail) = sym.split_at_mut(n);
        head[..cp].copy_from_slice(&tail[..cp]);
        sym
    }
}

impl Phy for PseudoSpeech {
    fn name(&self) -> &'static str {
        "pseudo-speech"
    }

    fn frame_len(&self, coded_len: usize) -> usize {
        self.pre_len + self.sym_len * (1 + self.data_symbols(coded_len))
    }

    fn modulate(&self, coded: &[u8], out: &mut Vec<f32>) {
        let coded_bits = coded.len() * 8;
        let data_symbols = self.data_symbols(coded.len());

        let mut phases = Vec::with_capacity(1 + data_symbols);
        phases.push(self.reference_phases());
        for s in 0..data_symbols {
            let prev = phases[s].clone();
            let mut ph = Vec::with_capacity(self.params.n_harmonics);
            for (k, &prev_phase) in prev.iter().enumerate() {
                let bits = self.bits_at(coded, s, k, coded_bits);
                let step = self.value_to_angle(bits);
                ph.push((prev_phase + step).rem_euclid(2.0 * PI));
            }
            phases.push(ph);
        }

        let mut frame = Vec::with_capacity(self.frame_len(coded.len()));
        frame.extend_from_slice(&sync::chirp());
        frame.resize(self.pre_len, 0.0);

        let mut symbols = Vec::with_capacity(phases.len() * self.sym_len);
        for ph in &phases {
            symbols.extend_from_slice(&self.synthesize_symbol(ph));
        }
        let peak = symbols.iter().fold(0.0f32, |m, &s| m.max(s.abs()));
        let scale = if peak > 1e-12 { 0.5 / peak } else { 1.0 };
        frame.extend(symbols.iter().map(|s| s * scale));
        out.extend_from_slice(&frame);
    }

    fn demodulate(&self, frame: &[f32], coded_len: usize) -> Vec<u8> {
        let p = &self.params;
        let data_symbols = self.data_symbols(coded_len);
        let n_sym = 1 + data_symbols;

        let mut drift: isize = 0;
        let mut symbols: Vec<Vec<Complex<f32>>> = Vec::with_capacity(n_sym);
        for s in 0..n_sym {
            let nominal = (self.pre_len + s * self.sym_len) as isize + drift;
            let o = self.timing_offset(frame, nominal);
            let carriers = self.carriers_at(frame, (nominal + o).max(0) as usize);
            drift += o;
            symbols.push(carriers);
        }

        let coded_bits = coded_len * 8;
        let mut out = vec![0u8; coded_len];
        for s in 1..n_sym {
            let d = s - 1;
            for (k, (cur, prev)) in symbols[s].iter().zip(symbols[s - 1].iter()).enumerate() {
                let start = d * p.n_harmonics * p.bits_per_harmonic + k * p.bits_per_harmonic;
                if start >= coded_bits {
                    break;
                }
                let diff = *cur * prev.conj();
                let bits = self.angle_to_bits(diff.arg());
                for b in 0..p.bits_per_harmonic {
                    let idx = start + b;
                    if idx >= coded_bits {
                        break;
                    }
                    let bit = (bits >> (p.bits_per_harmonic - 1 - b)) & 1;
                    out[idx / 8] |= bit << (7 - (idx % 8));
                }
            }
        }
        out
    }
}

fn xorshift32(mut x: u32) -> u32 {
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gray_roundtrip_all_values() {
        let phy = PseudoSpeech::new(PseudoSpeechParams::default());
        for v in 0..phy.levels() as u8 {
            let a = phy.value_to_angle(v);
            assert_eq!(phy.angle_to_bits(a), v, "value {v}");
            // Adjacent constellation points differ by one bit (Gray property), and small phase
            // error decodes to the same value.
            assert_eq!(phy.angle_to_bits(a + 0.1), v, "value {v} + jitter");
        }
    }

    #[test]
    fn clean_loopback_is_bit_exact() {
        use rand::{RngCore, SeedableRng};
        let phy = PseudoSpeech::new(PseudoSpeechParams::default());
        let coded_len = 56;
        let mut coded = vec![0u8; coded_len];
        rand_chacha::ChaCha8Rng::seed_from_u64(3).fill_bytes(&mut coded);
        let mut audio = Vec::new();
        phy.modulate(&coded, &mut audio);
        let peak = audio.iter().fold(0.0f32, |m, &s| m.max(s.abs()));
        assert!(peak <= 0.5 + 1e-6, "peak {peak}");
        let decoded = phy.demodulate(&audio, coded_len);
        assert_eq!(decoded, coded);
    }

    #[test]
    fn amplitude_change_does_not_affect_decode() {
        // DPSK is phase-only, so a denoiser/codec gain change must not corrupt data.
        use rand::{RngCore, SeedableRng};
        let phy = PseudoSpeech::new(PseudoSpeechParams::default());
        let coded_len = 56;
        let mut coded = vec![0u8; coded_len];
        rand_chacha::ChaCha8Rng::seed_from_u64(5).fill_bytes(&mut coded);
        let mut audio = Vec::new();
        phy.modulate(&coded, &mut audio);
        for s in &mut audio {
            *s *= 0.25; // 12 dB attenuation
        }
        assert_eq!(phy.demodulate(&audio, coded_len), coded);
    }
}

