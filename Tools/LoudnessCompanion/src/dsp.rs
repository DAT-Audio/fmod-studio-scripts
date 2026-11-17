// BS.1770-4 maths: sample decoding, K-weighting, gated integrated loudness and
// oversampled true peak. A port of the DATAssetLoudness module in the FMOD
// script, kept in the same structure so the two can be compared line by line.

use crate::header::{Encoding, Info};

// ── Decoding ────────────────────────────────────────────────────────────────

/// Decode `frames` frames from `bytes` (starting at offset 0) into planar f64.
pub fn decode(bytes: &[u8], frames: usize, info: &Info, planar: &mut [Vec<f64>]) {
    let ch = info.channels;
    let bps = info.bits;
    let big = info.big_endian;
    let stride = info.block_align;

    match (info.encoding, bps) {
        (Encoding::Float, 32) => {
            for n in 0..frames {
                let o = n * stride;
                for c in 0..ch {
                    let q = o + c * 4;
                    let w = [bytes[q], bytes[q + 1], bytes[q + 2], bytes[q + 3]];
                    planar[c][n] = if big { f32::from_be_bytes(w) } else { f32::from_le_bytes(w) } as f64;
                }
            }
        }
        (Encoding::Float, 64) => {
            for n in 0..frames {
                let o = n * stride;
                for c in 0..ch {
                    let q = o + c * 8;
                    let mut w = [0u8; 8];
                    w.copy_from_slice(&bytes[q..q + 8]);
                    planar[c][n] = if big { f64::from_be_bytes(w) } else { f64::from_le_bytes(w) };
                }
            }
        }
        (_, 8) => {
            // WAV 8-bit is unsigned with a 128 bias; AIFF 8-bit is signed.
            let unsigned = info.container == "WAV";
            for n in 0..frames {
                let o = n * stride;
                for c in 0..ch {
                    let v = bytes[o + c];
                    planar[c][n] = if unsigned {
                        (v as f64 - 128.0) / 128.0
                    } else {
                        (v as i8) as f64 / 128.0
                    };
                }
            }
        }
        (_, 16) => {
            for n in 0..frames {
                let o = n * stride;
                for c in 0..ch {
                    let q = o + c * 2;
                    let w = [bytes[q], bytes[q + 1]];
                    let v = if big { i16::from_be_bytes(w) } else { i16::from_le_bytes(w) };
                    planar[c][n] = v as f64 / 32768.0;
                }
            }
        }
        (_, 24) => {
            for n in 0..frames {
                let o = n * stride;
                for c in 0..ch {
                    let q = o + c * 3;
                    let raw: i32 = if big {
                        ((bytes[q] as i32) << 16) | ((bytes[q + 1] as i32) << 8) | bytes[q + 2] as i32
                    } else {
                        ((bytes[q + 2] as i32) << 16) | ((bytes[q + 1] as i32) << 8) | bytes[q] as i32
                    };
                    // Sign-extend the 24-bit value.
                    let v = (raw << 8) >> 8;
                    planar[c][n] = v as f64 / 8388608.0;
                }
            }
        }
        (_, 32) => {
            for n in 0..frames {
                let o = n * stride;
                for c in 0..ch {
                    let q = o + c * 4;
                    let w = [bytes[q], bytes[q + 1], bytes[q + 2], bytes[q + 3]];
                    let v = if big { i32::from_be_bytes(w) } else { i32::from_le_bytes(w) };
                    planar[c][n] = v as f64 / 2147483648.0;
                }
            }
        }
        _ => {}
    }
}

// ── K-weighting (BS.1770-4) ─────────────────────────────────────────────────
// Coefficients are re-derived for the file's own sample rate from the analog
// prototype; the standard only tabulates 48 kHz.

#[derive(Clone, Copy)]
pub struct Biquad {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

pub fn k_weight_coeffs(fs: f64) -> (Biquad, Biquad) {
    let f0 = 1681.974450955533;
    let g = 3.999843853973347;
    let q = 0.7071752369554196;
    let k = (std::f64::consts::PI * f0 / fs).tan();
    let vh = 10f64.powf(g / 20.0);
    let vb = vh.powf(0.4996667741545416);
    let den = 1.0 + k / q + k * k;
    let s1 = Biquad {
        b0: (vh + vb * k / q + k * k) / den,
        b1: 2.0 * (k * k - vh) / den,
        b2: (vh - vb * k / q + k * k) / den,
        a1: 2.0 * (k * k - 1.0) / den,
        a2: (1.0 - k / q + k * k) / den,
    };

    let f0 = 38.13547087602444;
    let q = 0.5003270373238773;
    let k = (std::f64::consts::PI * f0 / fs).tan();
    let den = 1.0 + k / q + k * k;
    let s2 = Biquad {
        b0: 1.0,
        b1: -2.0,
        b2: 1.0,
        a1: 2.0 * (k * k - 1.0) / den,
        a2: (1.0 - k / q + k * k) / den,
    };
    (s1, s2)
}

// ── Channel weights (BS.1770-4 table 3) ─────────────────────────────────────

const WAVE_SPEAKERS: [&str; 18] = [
    "FL", "FR", "FC", "LFE", "BL", "BR", "FLC", "FRC", "BC", "SL", "SR", "TC", "TFL", "TFC", "TFR", "TBL",
    "TBC", "TBR",
];

fn default_layout(ch: usize) -> Option<&'static [&'static str]> {
    match ch {
        1 => Some(&["FC"]),
        2 => Some(&["FL", "FR"]),
        3 => Some(&["FL", "FR", "FC"]),
        4 => Some(&["FL", "FR", "BL", "BR"]),
        5 => Some(&["FL", "FR", "FC", "BL", "BR"]),
        6 => Some(&["FL", "FR", "FC", "LFE", "BL", "BR"]),
        8 => Some(&["FL", "FR", "FC", "LFE", "BL", "BR", "SL", "SR"]),
        _ => None,
    }
}

fn weight_for(tag: &str) -> f64 {
    match tag {
        "LFE" => 0.0,
        "BL" | "BR" | "SL" | "SR" => 1.41,
        _ => 1.0,
    }
}

pub struct Weights {
    pub weights: Vec<f64>,
    pub assumed: bool,
}

pub fn channel_weights(ch: usize, mask: u32) -> Weights {
    let mut tags: Option<Vec<&str>> = None;
    if mask != 0 {
        let mut t = Vec::new();
        for (i, name) in WAVE_SPEAKERS.iter().enumerate() {
            if t.len() >= ch {
                break;
            }
            if mask & (1 << i) != 0 {
                t.push(*name);
            }
        }
        if t.len() == ch {
            tags = Some(t);
        }
    }
    let assumed = tags.is_none();
    if tags.is_none() {
        tags = default_layout(ch).map(|l| l.to_vec());
    }
    let weights = (0..ch)
        .map(|i| match &tags {
            Some(t) => weight_for(t[i]),
            None => 1.0,
        })
        .collect();
    Weights { weights, assumed }
}

// ── Integrated loudness ─────────────────────────────────────────────────────

#[derive(Clone, Copy, Default)]
struct FilterState {
    x1: f64,
    x2: f64,
    y1: f64,
    y2: f64,
    u1: f64,
    u2: f64,
    v1: f64,
    v2: f64,
}

pub struct LoudnessMeter {
    ch: usize,
    weights: Vec<f64>,
    s1: Biquad,
    s2: Biquad,
    sub_len: usize,
    st: Vec<FilterState>,
    subs: Vec<Vec<f64>>,
    acc: Vec<f64>,
    pos: Vec<usize>,
}

pub struct Integrated {
    /// None when the programme is shorter than one 400 ms gating block.
    pub lufs: Option<f64>,
    pub blocks: usize,
}

fn to_lufs(total: f64) -> f64 {
    if total > 0.0 {
        -0.691 + 10.0 * total.log10()
    } else {
        f64::NEG_INFINITY
    }
}

impl LoudnessMeter {
    pub fn new(ch: usize, fs: f64, weights: Vec<f64>) -> Self {
        let (s1, s2) = k_weight_coeffs(fs);
        LoudnessMeter {
            ch,
            weights,
            s1,
            s2,
            sub_len: (fs * 0.1).round() as usize,
            st: vec![FilterState::default(); ch],
            subs: vec![Vec::new(); ch],
            acc: vec![0.0; ch],
            pos: vec![0; ch],
        }
    }

    pub fn push(&mut self, planar: &[Vec<f64>], frames: usize) {
        let (s1, s2, sub_len) = (self.s1, self.s2, self.sub_len);
        for c in 0..self.ch {
            let x = &planar[c];
            let mut st = self.st[c];
            let mut acc = self.acc[c];
            let mut pos = self.pos[c];
            for n in 0..frames {
                let x0 = x[n];
                let y0 = s1.b0 * x0 + s1.b1 * st.x1 + s1.b2 * st.x2 - s1.a1 * st.y1 - s1.a2 * st.y2;
                st.x2 = st.x1;
                st.x1 = x0;
                st.y2 = st.y1;
                st.y1 = y0;
                let v0 = s2.b0 * y0 + s2.b1 * st.u1 + s2.b2 * st.u2 - s2.a1 * st.v1 - s2.a2 * st.v2;
                st.u2 = st.u1;
                st.u1 = y0;
                st.v2 = st.v1;
                st.v1 = v0;
                acc += v0 * v0;
                pos += 1;
                if pos == sub_len {
                    self.subs[c].push(acc);
                    acc = 0.0;
                    pos = 0;
                }
            }
            self.st[c] = st;
            self.acc[c] = acc;
            self.pos[c] = pos;
        }
    }

    /// A trailing partial 100 ms sub-block is discarded, as in libebur128.
    pub fn integrated(&self) -> Integrated {
        let mut n_subs = self.subs[0].len();
        for c in 1..self.ch {
            n_subs = n_subs.min(self.subs[c].len());
        }
        if n_subs < 4 {
            return Integrated { lufs: None, blocks: 0 };
        }

        let denom = (self.sub_len * 4) as f64;
        // Each gating block: per-channel mean square over 400 ms, and its loudness.
        let mut blocks: Vec<(Vec<f64>, f64)> = Vec::with_capacity(n_subs - 3);
        for j in 3..n_subs {
            let mut z = Vec::with_capacity(self.ch);
            let mut total = 0.0;
            for c in 0..self.ch {
                let s = &self.subs[c];
                let mean = (s[j] + s[j - 1] + s[j - 2] + s[j - 3]) / denom;
                z.push(mean);
                total += self.weights[c] * mean;
            }
            let l = to_lufs(total);
            blocks.push((z, l));
        }

        let mean_loudness = |items: &[&(Vec<f64>, f64)]| -> f64 {
            let mut tot = 0.0;
            for c in 0..self.ch {
                let mut s = 0.0;
                for it in items {
                    s += it.0[c];
                }
                tot += self.weights[c] * (s / items.len() as f64);
            }
            to_lufs(tot)
        };

        let abs_kept: Vec<&(Vec<f64>, f64)> = blocks.iter().filter(|b| b.1 > -70.0).collect();
        if abs_kept.is_empty() {
            return Integrated { lufs: Some(f64::NEG_INFINITY), blocks: blocks.len() };
        }
        let rel_gate = mean_loudness(&abs_kept) - 10.0;
        let rel_kept: Vec<&(Vec<f64>, f64)> = abs_kept.iter().copied().filter(|b| b.1 > rel_gate).collect();
        if rel_kept.is_empty() {
            return Integrated { lufs: Some(f64::NEG_INFINITY), blocks: blocks.len() };
        }
        Integrated { lufs: Some(mean_loudness(&rel_kept)), blocks: blocks.len() }
    }
}

// ── True peak (BS.1770-4 Annex 2) ───────────────────────────────────────────
// Same interpolator as the script: 32 taps per phase, Kaiser beta 5. Only the
// neighbourhoods of loud samples are oversampled.

const TAPS_PER_PHASE: usize = 32;
const KAISER_BETA: f64 = 5.0;
const CANDIDATE_MARGIN_DB: f64 = 12.0;

fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0;
    let mut term = 1.0;
    for k in 1..40 {
        term *= (x / 2.0) / k as f64;
        sum += term * term;
    }
    sum
}

fn make_polyphase(phases: usize, taps: usize) -> Vec<Vec<f64>> {
    let l = phases * taps;
    let mid = (l as f64 - 1.0) / 2.0;
    let i0b = bessel_i0(KAISER_BETA);
    let mut h = vec![0.0; l];
    for (i, hv) in h.iter_mut().enumerate() {
        let t = (i as f64 - mid) / phases as f64;
        let s = if t.abs() < 1e-12 {
            1.0
        } else {
            (std::f64::consts::PI * t).sin() / (std::f64::consts::PI * t)
        };
        let r = 2.0 * (i as f64 / (l as f64 - 1.0)) - 1.0;
        *hv = s * bessel_i0(KAISER_BETA * (1.0 - r * r).max(0.0).sqrt()) / i0b;
    }
    let mut banks = Vec::with_capacity(phases);
    for p in 0..phases {
        let mut bank: Vec<f64> = (0..taps).map(|k| h[k * phases + p]).collect();
        let sum: f64 = bank.iter().sum();
        for v in bank.iter_mut() {
            *v /= sum; // unity DC gain per phase
        }
        banks.push(bank);
    }
    banks
}

/// >= 4x at <= 48 kHz; 2x to 96 kHz; above that the sample peak is already close.
pub fn phases_for_rate(fs: u32) -> usize {
    if fs <= 48000 {
        4
    } else if fs <= 96000 {
        2
    } else {
        1
    }
}

pub struct TruePeak {
    pub enabled: bool,
    pub best: f64,
    phases: usize,
    banks: Vec<Vec<f64>>,
    half: usize,
    thresh: f64,
    ch: usize,
    buf: Vec<Vec<f64>>,
    buf_start: i64,
    next_eval: i64,
}

impl TruePeak {
    pub fn new(ch: usize, fs: u32, sample_peak: f64) -> Self {
        let phases = phases_for_rate(fs);
        let enabled = phases > 1 && sample_peak > 0.0;
        let mut tp = TruePeak {
            enabled,
            best: sample_peak,
            phases,
            banks: Vec::new(),
            half: TAPS_PER_PHASE >> 1,
            thresh: sample_peak * 10f64.powf(-CANDIDATE_MARGIN_DB / 20.0),
            ch,
            buf: vec![Vec::new(); ch],
            buf_start: 0,
            next_eval: 0,
        };
        if enabled {
            tp.banks = make_polyphase(phases, TAPS_PER_PHASE);
        }
        tp
    }

    pub fn push(&mut self, planar: &[Vec<f64>], frames: usize, is_last: bool) {
        if !self.enabled {
            return;
        }
        let half = self.half as i64;
        let taps = TAPS_PER_PHASE;
        let phases = self.phases;

        for c in 0..self.ch {
            self.buf[c].extend_from_slice(&planar[c][..frames]);
        }
        let buf_len = self.buf[0].len() as i64;
        let buf_start = self.buf_start;

        // Evaluating index g needs samples [g-half+1, g+half]. Stay inside the
        // buffer unless this is the final chunk, where the tail is zero-padded.
        let mut eval_from = self.next_eval.max(buf_start + half - 1);
        let eval_to = if is_last { buf_start + buf_len } else { buf_start + buf_len - half };
        if eval_from < 0 {
            eval_from = 0;
        }

        let at = |x: &[f64], g: i64| -> f64 {
            let idx = g - buf_start;
            if idx >= 0 && (idx as usize) < x.len() {
                x[idx as usize].abs()
            } else {
                0.0
            }
        };

        for c in 0..self.ch {
            let x = &self.buf[c];
            let mut g = eval_from;
            let mut cursor: i64 = -1;
            while g < eval_to {
                if at(x, g) < self.thresh {
                    g += 1;
                    continue;
                }
                let start = g;
                while g < eval_to {
                    if at(x, g) < self.thresh {
                        break;
                    }
                    g += 1;
                }
                let mut lo = start - half;
                let mut hi = g + half;
                if lo < eval_from {
                    lo = eval_from;
                }
                if hi > eval_to {
                    hi = eval_to;
                }
                if lo <= cursor {
                    lo = cursor + 1;
                }

                for i in lo..hi {
                    for p in 0..phases {
                        let bank = &self.banks[p];
                        let mut acc = 0.0;
                        for k in 0..taps {
                            let idx = i - half + 1 + k as i64 - buf_start;
                            if idx >= 0 && idx < buf_len {
                                acc += bank[k] * x[idx as usize];
                            }
                        }
                        let a = acc.abs();
                        if a > self.best {
                            self.best = a;
                        }
                    }
                }
                if hi - 1 > cursor {
                    cursor = hi - 1;
                }
            }
        }

        self.next_eval = eval_to;
        // Keep enough tail for the next chunk's filter reach.
        let keep = buf_len.min(taps as i64 + half) as usize;
        for c in 0..self.ch {
            let len = self.buf[c].len();
            self.buf[c].drain(..len - keep);
        }
        self.buf_start = buf_start + buf_len - keep as i64;
    }
}
