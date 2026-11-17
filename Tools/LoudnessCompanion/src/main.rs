// dat_loudness: a silent, one-shot companion for the FMOD Studio script
// "Detect Loudness of Selected Assets". It reads each file itself, prints one
// JSON object per line to stdout, and exits. It has no window and no FMOD
// dependency, so it behaves the same on FMOD 2.02, 2.03 and 2.04.
//
// Usage:  dat_loudness [--max-mb N] <file>...
//         dat_loudness --version
//
// Output (one line per input file, in the order given):
//   {"path":"...","ok":true,"lufs":-23.5,"lufsNote":"","truePeak":-7.5,
//    "samplePeak":-7.5,"frames":...,"duration":...,"rate":...,"channels":...,
//    "bits":...,"encoding":"pcm","container":"WAV","blocks":...,
//    "oversampled":true,"layoutAssumed":false}
//   {"path":"...","ok":false,"error":"..."}
// Non-finite values are sent as null. lufsNote is "short" (under 400 ms) or
// "silent" (fully gated); otherwise it is empty.

mod analyse;
mod compressed;
mod dsp;
mod header;

use std::ffi::OsString;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::process::ExitCode;

pub const VERSION: &str = "0.2.0";

fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_num(v: f64) -> String {
    if v.is_finite() {
        format!("{}", v)
    } else {
        "null".into()
    }
}

fn ok_line(path: &str, a: &analyse::Analysis) -> String {
    let (lufs, note) = match a.lufs {
        None => ("null".to_string(), "short"),
        Some(v) if v.is_finite() => (json_num(v), ""),
        Some(_) => ("null".to_string(), "silent"),
    };
    format!(
        "{{\"path\":{},\"ok\":true,\"lufs\":{},\"lufsNote\":\"{}\",\"truePeak\":{},\"samplePeak\":{},\
\"frames\":{},\"duration\":{},\"rate\":{},\"channels\":{},\"bits\":{},\"encoding\":\"{}\",\
\"container\":\"{}\",\"blocks\":{},\"oversampled\":{},\"layoutAssumed\":{}}}",
        json_str(path),
        lufs,
        note,
        json_num(a.true_peak_db),
        json_num(a.sample_peak_db),
        a.frames,
        json_num(a.duration),
        a.info.sample_rate,
        a.info.channels,
        a.info.bits,
        match a.info.encoding {
            header::Encoding::Pcm => "pcm",
            header::Encoding::Float => "float",
            header::Encoding::Decoded => "decoded",
        },
        a.info.container,
        a.gating_blocks,
        a.oversampled,
        a.layout_assumed,
    )
}

fn err_line(path: &str, error: &str) -> String {
    format!("{{\"path\":{},\"ok\":false,\"error\":{}}}", json_str(path), json_str(error))
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1).map(|a: OsString| a.to_string_lossy().into_owned());
    let mut max_mb: f64 = 200.0;
    let mut paths: Vec<String> = Vec::new();
    let mut literal = false;

    while let Some(arg) = args.next() {
        if !literal && arg == "--" {
            literal = true;
        } else if !literal && arg == "--version" {
            println!("dat_loudness {}", VERSION);
            return ExitCode::SUCCESS;
        } else if !literal && arg == "--max-mb" {
            match args.next().and_then(|v| v.parse::<f64>().ok()) {
                Some(v) if v > 0.0 => max_mb = v,
                _ => {
                    eprintln!("dat_loudness: --max-mb needs a positive number");
                    return ExitCode::from(2);
                }
            }
        } else {
            paths.push(arg);
        }
    }

    if paths.is_empty() {
        eprintln!("usage: dat_loudness [--max-mb N] <file>...   (dat_loudness --version)");
        return ExitCode::from(2);
    }

    let max_bytes = (max_mb * 1048576.0) as u64;
    let stdout = std::io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    for p in &paths {
        let line = match analyse::analyse_file(Path::new(p), max_bytes) {
            Ok(a) => ok_line(p, &a),
            Err(e) => err_line(p, &e),
        };
        if writeln!(out, "{}", line).is_err() {
            return ExitCode::FAILURE;
        }
    }
    let _ = out.flush();
    ExitCode::SUCCESS
}
