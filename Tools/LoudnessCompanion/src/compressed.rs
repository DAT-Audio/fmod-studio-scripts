// Compressed and other non-PCM formats, decoded with Symphonia: MP3 (and MP1/MP2),
// AAC/M4A/MP4, ALAC, FLAC, Ogg Vorbis, CAF and any container Symphonia reads, plus
// WAV/AIFF variants the PCM parser doesn't handle (e.g. ADPCM). Decoded audio goes
// through the same meter and true-peak code as PCM, as f64 planar chunks.
//
// Two decode passes, like the PCM path: loudness and sample peak first, then true
// peak. Each pass decodes from the start again, so memory stays at one packet.

use std::fs::File;
use std::path::Path;

use symphonia::core::codecs::audio::AudioDecoder;
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

pub struct Stream {
    pub container: &'static str,
    pub rate: u32,
    pub channels: usize,
}

fn container_name(ext: &str) -> &'static str {
    match ext {
        "mp3" | "mp2" | "mp1" => "MP3",
        "m4a" | "mp4" | "m4b" | "aac" => "AAC/M4A",
        "ogg" | "oga" | "opus" => "Ogg",
        "flac" => "FLAC",
        "caf" => "CAF",
        "aif" | "aiff" | "aifc" => "AIFF",
        "wav" | "wave" => "WAV",
        _ => "compressed",
    }
}

fn extension(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// Opens the file and returns the format reader, its default audio track id,
/// and a decoder for it.
fn open(
    path: &Path,
) -> Result<(Box<dyn FormatReader>, u32, Box<dyn AudioDecoder>), String> {
    let file = File::open(path).map_err(|_| "could not reopen the file for analysis".to_string())?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    let ext = extension(path);
    if !ext.is_empty() {
        hint.with_extension(&ext);
    }
    let fmt_opts: FormatOptions = Default::default();
    let meta_opts: MetadataOptions = Default::default();
    let format = symphonia::default::get_probe()
        .probe(&hint, mss, fmt_opts, meta_opts)
        .map_err(|e| format!("unsupported or unreadable audio file ({})", e))?;

    let (track_id, params) = {
        let track = format
            .default_track(TrackType::Audio)
            .ok_or_else(|| "no audio track in the file".to_string())?;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .cloned()
            .ok_or_else(|| "audio track has no codec parameters".to_string())?;
        (track.id, params)
    };

    let dec_opts = AudioDecoderOptions::default(); // gapless trimming on, as ffmpeg does
    let decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&params, &dec_opts)
        .map_err(|e| format!("no decoder for this audio format ({})", e))?;
    Ok((format, track_id, decoder))
}

/// True if Symphonia can open the file at all (container and codec recognised).
pub fn can_open(path: &Path) -> bool {
    open(path).is_ok()
}

/// Probes the file. Returns the stream description, or an error text suitable
/// for reporting (the caller decides whether to show it).
pub fn describe(path: &Path) -> Result<Stream, String> {
    // Rate and channels come from the first decoded buffer; decode one packet.
    let mut found: Option<Stream> = None;
    decode_each(path, |buf_rate, buf_ch, _planar, _n| {
        found = Some(Stream {
            container: container_name(&extension(path)),
            rate: buf_rate,
            channels: buf_ch,
        });
        Ok(false) // stop after the first buffer
    })?;
    found.ok_or_else(|| "no decodable audio in the file".to_string())
}

/// Decodes the whole file, calling `cb(rate, channels, planar, frames)` for each
/// decoded buffer. `planar` holds `channels` vectors of at least `frames` samples.
/// Return Ok(false) from `cb` to stop early. Returns total frames decoded.
pub fn decode_each<F>(path: &Path, mut cb: F) -> Result<u64, String>
where
    F: FnMut(u32, usize, &[Vec<f64>], usize) -> Result<bool, String>,
{
    let (mut format, track_id, mut decoder) = open(path)?;
    let mut planes_f32: Vec<Vec<f32>> = Vec::new();
    let mut planar64: Vec<Vec<f64>> = Vec::new();
    let mut total: u64 = 0;
    let mut packet_no: u64 = 0;

    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(e) => return Err(format!("read error at packet {}: {}", packet_no, e)),
        };
        packet_no += 1;
        if packet.track_id != track_id {
            continue;
        }
        let buf = match decoder.decode(&packet) {
            Ok(b) => b,
            // A corrupt packet makes the measurement unreliable: fail the file rather
            // than report numbers with a hole in them.
            Err(SymError::DecodeError(e)) => {
                return Err(format!("decode error at packet {}: {}", packet_no, e));
            }
            Err(e) => return Err(format!("decode failed at packet {}: {}", packet_no, e)),
        };

        let frames = buf.frames();
        if frames == 0 {
            continue;
        }
        let spec = buf.spec();
        let rate = spec.rate();
        let ch = spec.channels().count();
        if planes_f32.len() != ch {
            planes_f32 = vec![Vec::new(); ch];
            planar64 = vec![Vec::new(); ch];
        }
        for p in planes_f32.iter_mut() {
            p.clear();
            p.resize(frames, 0.0);
        }
        buf.copy_to_slice_planar::<f32, _>(&mut planes_f32);
        for c in 0..ch {
            planar64[c].clear();
            planar64[c].extend(planes_f32[c].iter().map(|&v| v as f64));
        }
        total += frames as u64;
        if !cb(rate, ch, &planar64, frames)? {
            break;
        }
    }
    Ok(total)
}
