# LoudnessCompanion

The helper behind **Detect Loudness of Selected Assets** (*Audit & Detect* in the
DAT-audio Utilities pack). Version 0.2.0.

It measures the audio files itself: integrated loudness (LUFS-I, ITU-R BS.1770-4),
true peak (dBTP, oversampled) and sample peak (dBFS). It reads:

- **Uncompressed:** WAV (including WAVE_FORMAT_EXTENSIBLE and RF64), AIFF and AIFC, at
  8, 16, 24 and 32-bit integer and 32 and 64-bit float.
- **Compressed:** MP3 (and MP1/MP2), AAC and M4A/MP4, ALAC, FLAC, Ogg Vorbis, CAF and
  ADPCM WAV. Gapless trimming is on, as in ffmpeg.

**Opus is not supported**, and any file the helper can't read is reported as skipped
with the reason.

It has no window. The script starts it once for the whole selection, it prints one
JSON line per file, and it exits. It does not use FMOD's libraries or scripting file
API, so the same helper serves FMOD Studio 2.02, 2.03 and 2.04.

## Files

- `dat_loudness`: macOS (Apple silicon).
- `dat_loudness.exe`: 64-bit Windows. Built, but not yet run in FMOD Studio.
- `THIRD_PARTY_NOTICES.txt`: the licences of the third-party code compiled in, and where to get each one's source.

Nothing to install: keep these files in this folder. No FMOD libraries are needed.

It isn't signed yet, so the first run may be blocked:

- **macOS** ("can't be opened" or "unidentified developer"): open `dat_loudness` once
  from Finder with right-click → Open, or allow it under System Settings → Privacy &
  Security. In Terminal: `xattr -d com.apple.quarantine "<path to>/dat_loudness"`.
  If it isn't executable after a copy, run `chmod +x "<path to>/dat_loudness"`.
- **Windows** ("Windows protected your PC"): choose **More info → Run anyway** the
  first time. If Studio reports it couldn't start the helper, double-click
  `dat_loudness.exe` once in File Explorer and allow it there.

## Use

The script calls it for you. By hand (macOS):

```sh
./dat_loudness --max-mb 200 "/path/to/a.wav" "/path/to/b.mp3"
./dat_loudness --version
```

Each file gives one line of JSON. A measured file:

```json
{"path":"/path/to/a.wav","ok":true,"lufs":-23.5,"lufsNote":"","truePeak":-7.5,"samplePeak":-7.5,"frames":240000,"duration":5.0,"rate":48000,"channels":2,"bits":16,"encoding":"pcm","container":"WAV","blocks":2,"oversampled":true,"layoutAssumed":false}
```

Compressed files report `"encoding":"decoded"` and their format as `"container"`
(for example `"MP3"`, `"AAC/M4A"`, `"FLAC"`, `"Ogg"`). A file it can't measure:

```json
{"path":"/path/to/c.opus","ok":false,"error":"unsupported Ogg stream (Opus is not supported)"}
```

Values that have no finite number are `null`. `lufsNote` is `"short"` when the file is
under 400 ms (no integrated loudness) and `"silent"` when it is digital silence or
everything is gated out. `--max-mb` skips larger files (default 200 MB).

If this helper is missing, Detect Loudness falls back to its own code, which reads
only uncompressed WAV and AIFF; compressed files are listed as skipped there. On FMOD
2.02 that code can't read the file data at all, so those files are reported as skipped.

## Accuracy

On the uncompressed test set, the helper matches the script's own maths to
floating-point precision. Against ffmpeg's `ebur128` (which decodes the same files),
LUFS-I agrees within 0.05 dB and true peak within 0.15 dB, for PCM and for the
compressed test files (MP3, AAC, ALAC, FLAC, Ogg Vorbis and ADPCM).

Speed: about half a second per minute of audio.
