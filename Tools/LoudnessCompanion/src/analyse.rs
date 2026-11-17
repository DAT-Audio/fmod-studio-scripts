// Per-file analysis: header, then two streamed passes over the audio data
// (loudness and sample peak, then true peak). Mirrors analyseFile() in the
// FMOD script. The file is read directly from disk, so no FMOD API is used
// and the result does not depend on the FMOD version.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::compressed;
use crate::dsp::{self, LoudnessMeter, TruePeak};
use crate::header::{self, Encoding, Info};

const HEAD_BYTES: u64 = 65536;
/// Roughly 1 MB of audio per chunk, as in the script.
const CHUNK_BYTES: usize = 1024 * 1024;

pub struct Analysis {
    pub info: Info,
    pub frames: u64,
    pub duration: f64,
    /// None = shorter than one 400 ms gating block. Some(-inf) = silent or fully gated.
    pub lufs: Option<f64>,
    pub gating_blocks: usize,
    pub true_peak_db: f64,
    pub sample_peak_db: f64,
    pub oversampled: bool,
    pub layout_assumed: bool,
}

fn db(v: f64) -> f64 {
    if v > 0.0 {
        20.0 * v.log10()
    } else {
        f64::NEG_INFINITY
    }
}

fn read_full(f: &mut File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut got = 0;
    while got < buf.len() {
        let n = f.read(&mut buf[got..])?;
        if n == 0 {
            break;
        }
        got += n;
    }
    Ok(got)
}

/// Streams `max_frames` frames of audio from the data chunk, decoding them in
/// chunks. `cb(planar, n, is_last)` is called per chunk. Returns frames read.
fn stream<F>(
    path: &Path,
    info: &Info,
    max_frames: u64,
    frames_per_chunk: usize,
    planar: &mut [Vec<f64>],
    mut cb: F,
) -> Result<u64, String>
where
    F: FnMut(&[Vec<f64>], usize, bool),
{
    let mut f = File::open(path).map_err(|_| "could not reopen the file for analysis".to_string())?;
    f.seek(SeekFrom::Start(info.data_offset))
        .map_err(|e| format!("could not seek to the audio data: {}", e))?;
    let ba = info.block_align;
    let mut bytes = vec![0u8; frames_per_chunk * ba];
    let mut done: u64 = 0;
    while done < max_frames {
        let want = (max_frames - done).min(frames_per_chunk as u64) as usize;
        let got = read_full(&mut f, &mut bytes[..want * ba]).map_err(|e| format!("read error: {}", e))?;
        let n = got / ba;
        if n == 0 {
            break;
        }
        dsp::decode(&bytes, n, info, planar);
        done += n as u64;
        cb(planar, n, done >= max_frames);
        if n < want {
            break;
        }
    }
    Ok(done)
}

pub fn analyse_file(path: &Path, max_bytes: u64) -> Result<Analysis, String> {
    let mut f = File::open(path).map_err(|_| "could not open the file on disk".to_string())?;
    let size = f
        .metadata()
        .map(|m| m.len())
        .map_err(|_| "file is empty or unreadable".to_string())?;
    if size == 0 {
        return Err("file is empty or unreadable".into());
    }
    if size > max_bytes {
        return Err(format!("skipped — {:.1} MB is over the size limit", size as f64 / 1048576.0));
    }

    let mut head = vec![0u8; size.min(HEAD_BYTES) as usize];
    let got = read_full(&mut f, &mut head).map_err(|e| format!("read error: {}", e))?;
    head.truncate(got);
    drop(f);
    let info = match header::parse(&head, size) {
        Ok(info) => info,
        // Not a PCM WAV/AIFF we read directly. Try the general decoder; if it
        // can't open the file either, report the PCM parser's reason.
        Err(header_err) => {
            return if compressed::can_open(path) {
                analyse_decoded(path)
            } else {
                Err(header_err)
            };
        }
    };
    analyse_pcm(path, info)
}

/// Uncompressed PCM / float WAV, RF64, AIFF and AIFC, read directly from disk.
fn analyse_pcm(path: &Path, info: Info) -> Result<Analysis, String> {

    let mut total_frames = info.data_bytes / info.block_align as u64;
    if total_frames == 0 {
        return Err("no audio frames in the data chunk".into());
    }

    let ch = info.channels;
    let cw = dsp::channel_weights(ch, info.channel_mask);
    let mut meter = LoudnessMeter::new(ch, info.sample_rate as f64, cw.weights.clone());
    let mut sample_peak = 0.0f64;

    let frames_per_chunk = ((CHUNK_BYTES / info.block_align).max(1) as u64).min(total_frames) as usize;
    let mut planar: Vec<Vec<f64>> = vec![vec![0.0; frames_per_chunk]; ch];

    // ── Pass 1: loudness + sample peak ──
    total_frames = stream(path, &info, total_frames, frames_per_chunk, &mut planar, |p, n, _| {
        for c in 0..ch {
            for &v in &p[c][..n] {
                let a = v.abs();
                if a > sample_peak {
                    sample_peak = a;
                }
            }
        }
        meter.push(p, n);
    })?;
    if total_frames == 0 {
        return Err("file is truncated".into());
    }
    let integ = meter.integrated();

    // ── Pass 2: true peak, now that the sample peak is known ──
    let mut tp = TruePeak::new(ch, info.sample_rate, sample_peak);
    if tp.enabled {
        stream(path, &info, total_frames, frames_per_chunk, &mut planar, |p, n, is_last| {
            tp.push(p, n, is_last);
        })?;
    }

    let duration = total_frames as f64 / info.sample_rate as f64;
    Ok(Analysis {
        frames: total_frames,
        duration,
        lufs: integ.lufs,
        gating_blocks: integ.blocks,
        true_peak_db: db(tp.best),
        sample_peak_db: db(sample_peak),
        oversampled: tp.enabled,
        layout_assumed: cw.assumed,
        info,
    })
}

/// Compressed and other decoder-only formats, decoded with Symphonia.
fn analyse_decoded(path: &Path) -> Result<Analysis, String> {
    let desc = compressed::describe(path)?;
    let ch = desc.channels;
    let rate = desc.rate;
    let cw = dsp::channel_weights(ch, 0); // no channel mask from the decoder: standard layout
    let mut meter = LoudnessMeter::new(ch, rate as f64, cw.weights.clone());
    let mut sample_peak = 0.0f64;

    // Pass 1: loudness + sample peak.
    let total = compressed::decode_each(path, |_r, _c, p, n| {
        for c in 0..ch {
            for &v in &p[c][..n] {
                let a = v.abs();
                if a > sample_peak {
                    sample_peak = a;
                }
            }
        }
        meter.push(p, n);
        Ok(true)
    })?;
    if total == 0 {
        return Err("no audio frames in the data chunk".into());
    }
    let integ = meter.integrated();

    // Pass 2: true peak, now the sample peak is known.
    let mut tp = TruePeak::new(ch, rate, sample_peak);
    if tp.enabled {
        let mut done: u64 = 0;
        compressed::decode_each(path, |_r, _c, p, n| {
            done += n as u64;
            tp.push(p, n, done >= total);
            Ok(true)
        })?;
    }

    let info = Info {
        container: desc.container,
        encoding: Encoding::Decoded,
        channels: ch,
        sample_rate: rate,
        bits: 0,
        block_align: 0,
        channel_mask: 0,
        data_offset: 0,
        data_bytes: 0,
        big_endian: false,
    };
    Ok(Analysis {
        info,
        frames: total,
        duration: total as f64 / rate as f64,
        lufs: integ.lufs,
        gating_blocks: integ.blocks,
        true_peak_db: db(tp.best),
        sample_peak_db: db(sample_peak),
        oversampled: tp.enabled,
        layout_assumed: cw.assumed,
    })
}
