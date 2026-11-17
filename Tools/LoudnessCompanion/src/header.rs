// WAV / RF64 / AIFF / AIFC header parsing. A port of parseHeader() in the FMOD
// script (Detect Loudness of Selected Assets.js), with the same error texts so
// the two implementations report identically.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Pcm,
    Float,
    /// Compressed, decoded by Symphonia (no PCM layout of its own).
    Decoded,
}

#[derive(Clone, Debug)]
pub struct Info {
    pub container: &'static str,
    pub encoding: Encoding,
    pub channels: usize,
    pub sample_rate: u32,
    pub bits: u32,
    pub block_align: usize,
    pub channel_mask: u32,
    pub data_offset: u64,
    pub data_bytes: u64,
    pub big_endian: bool,
}

fn tag4(b: &[u8], o: usize) -> String {
    b[o..o + 4].iter().map(|&c| if (0x20..=0x7e).contains(&c) { c as char } else { '?' }).collect()
}
fn u16le(b: &[u8], o: usize) -> u32 {
    b[o] as u32 | ((b[o + 1] as u32) << 8)
}
fn u32le(b: &[u8], o: usize) -> u64 {
    (b[o] as u64) | ((b[o + 1] as u64) << 8) | ((b[o + 2] as u64) << 16) | ((b[o + 3] as u64) << 24)
}
fn u16be(b: &[u8], o: usize) -> u32 {
    ((b[o] as u32) << 8) | b[o + 1] as u32
}
fn u32be(b: &[u8], o: usize) -> u64 {
    ((b[o] as u64) << 24) | ((b[o + 1] as u64) << 16) | ((b[o + 2] as u64) << 8) | b[o + 3] as u64
}

/// 80-bit IEEE extended precision, as AIFF stores its sample rate.
fn f80_from(b: &[u8], o: usize) -> f64 {
    let expon_raw = u16be(b, o);
    let sign = if expon_raw & 0x8000 != 0 { -1.0 } else { 1.0 };
    let expon = (expon_raw & 0x7fff) as i32;
    let hi = u32be(b, o + 2) as f64;
    let lo = u32be(b, o + 6) as f64;
    if expon == 0 && hi == 0.0 && lo == 0.0 {
        return 0.0;
    }
    sign * (hi * 2f64.powi(expon - 16383 - 31) + lo * 2f64.powi(expon - 16383 - 63))
}

/// `head` is the first bytes of the file; `file_size` is the whole file.
pub fn parse(head: &[u8], file_size: u64) -> Result<Info, String> {
    if head.len() < 12 {
        return Err("file is too small to be audio".into());
    }
    let riff = tag4(head, 0);

    if riff == "RIFF" || riff == "RF64" {
        if tag4(head, 8) != "WAVE" {
            let hx: String = head[..12].iter().map(|b| format!("{:02x} ", b)).collect();
            return Err(format!(
                "RIFF file is not WAVE (first bytes hex: {}; file size {})",
                hx, file_size
            ));
        }
        let mut pos: usize = 12;
        let mut fmt: Option<(u32, usize, u32, usize, u32, u32)> = None; // tag, ch, sr, blockAlign, bits, mask
        let mut data_offset: i64 = -1;
        let mut data_bytes: u64 = 0;
        let mut ds64_size: i64 = -1;

        while pos + 8 <= head.len() {
            let id = tag4(head, pos);
            let size = u32le(head, pos + 4);
            let body = pos + 8;

            if id == "ds64" {
                if body + 16 <= head.len() {
                    ds64_size = (u32le(head, body + 8) + u32le(head, body + 12) * 4294967296) as i64;
                }
            } else if id == "fmt " {
                if body + 16 > head.len() {
                    return Err("truncated fmt chunk".into());
                }
                let mut tag = u16le(head, body);
                let channels = u16le(head, body + 2) as usize;
                let sr = u32le(head, body + 4) as u32;
                let block_align = u16le(head, body + 12) as usize;
                let bits = u16le(head, body + 14);
                let mut mask = 0u32;
                // WAVE_FORMAT_EXTENSIBLE: the real format tag is the first two
                // bytes of the SubFormat GUID.
                if tag == 0xFFFE && size >= 40 && body + 40 <= head.len() {
                    mask = u32le(head, body + 20) as u32;
                    tag = u16le(head, body + 24);
                }
                fmt = Some((tag, channels, sr, block_align, bits, mask));
            } else if id == "data" {
                data_offset = body as i64;
                data_bytes = if size == 0xFFFF_FFFF && ds64_size >= 0 { ds64_size as u64 } else { size };
                break;
            }
            pos = body + size as usize + (size as usize & 1);
        }

        let (tag, channels, sr, block_align_raw, bits, mask) = fmt.ok_or("no fmt chunk found")?;
        if data_offset < 0 {
            return Err("no data chunk found".into());
        }
        let encoding = match tag {
            1 => Encoding::Pcm,
            3 => Encoding::Float,
            _ => return Err(format!("unsupported WAV encoding (format tag {})", tag)),
        };
        if channels == 0 || sr == 0 {
            return Err("invalid fmt chunk".into());
        }
        let block_align = if block_align_raw > 0 { block_align_raw } else { channels * bits as usize / 8 };
        if block_align == 0 {
            return Err("invalid block alignment".into());
        }
        let data_offset = data_offset as u64;
        let avail = file_size.saturating_sub(data_offset);
        if data_bytes == 0 || data_bytes > avail {
            data_bytes = avail;
        }
        return Ok(Info {
            container: "WAV",
            encoding,
            channels,
            sample_rate: sr,
            bits,
            block_align,
            channel_mask: mask,
            data_offset,
            data_bytes,
            big_endian: false,
        });
    }

    if riff == "FORM" && (tag4(head, 8) == "AIFF" || tag4(head, 8) == "AIFC") {
        let is_aifc = tag4(head, 8) == "AIFC";
        let mut p: usize = 12;
        let mut comm: Option<(usize, u32, f64)> = None; // channels, bits, rate
        let mut compression = String::from("NONE");
        let mut off: i64 = -1;
        let mut bytes: i64 = 0;

        while p + 8 <= head.len() {
            let cid = tag4(head, p);
            let csz = u32be(head, p + 4) as i64;
            let cb = p + 8;
            if cid == "COMM" {
                if cb + 18 > head.len() {
                    return Err("truncated COMM chunk".into());
                }
                comm = Some((
                    u16be(head, cb) as usize,
                    u16be(head, cb + 6),
                    f80_from(head, cb + 8),
                ));
                if is_aifc && csz >= 22 && cb + 22 <= head.len() {
                    compression = tag4(head, cb + 18);
                }
            } else if cid == "SSND" {
                if cb + 8 > head.len() {
                    return Err("truncated SSND chunk".into());
                }
                let d_off = u32be(head, cb) as i64;
                off = (cb + 8) as i64 + d_off;
                bytes = csz - 8 - d_off;
                break;
            }
            p = (cb as i64 + csz + (csz & 1)) as usize;
        }

        let (channels, bits_raw, rate) = comm.ok_or("no COMM chunk found")?;
        if off < 0 {
            return Err("no SSND chunk found".into());
        }
        let (encoding, big_endian, bits) = match compression.as_str() {
            "NONE" | "twos" => (Encoding::Pcm, true, bits_raw),
            "sowt" => (Encoding::Pcm, false, bits_raw),
            "fl32" | "FL32" => (Encoding::Float, true, 32),
            "fl64" | "FL64" => (Encoding::Float, true, 64),
            other => {
                return Err(format!(
                    "unsupported AIFF compression '{}'",
                    other.chars().map(|c| if (' '..='~').contains(&c) { c } else { '?' }).collect::<String>()
                ))
            }
        };
        let block_align = channels * bits as usize / 8;
        if block_align == 0 || channels == 0 {
            return Err("invalid COMM chunk".into());
        }
        let data_offset = off as u64;
        let avail = file_size.saturating_sub(data_offset) as i64;
        if bytes <= 0 || bytes > avail {
            bytes = avail;
        }
        return Ok(Info {
            container: if is_aifc { "AIFC" } else { "AIFF" },
            encoding,
            channels,
            sample_rate: rate.round() as u32,
            bits,
            block_align,
            channel_mask: 0,
            data_offset,
            data_bytes: bytes as u64,
            big_endian,
        });
    }

    if riff == "OggS" {
        return Err("unsupported Ogg stream (Opus is not supported)".into());
    }
    if riff == "fLaC" {
        return Err("unreadable FLAC file".into());
    }
    if head[0] == 0x49 && head[1] == 0x44 && head[2] == 0x33 {
        return Err("unreadable MP3 file".into());
    }
    if head[0] == 0xFF && (head[1] & 0xE0) == 0xE0 {
        return Err("unreadable MP3 file".into());
    }
    Err(format!("unrecognised file type '{}'", riff))
}
