use std::{fs, path::Path, process::Command};

use soundskip::{
    Error, Manifest,
    mp3::{self, Mp3Audio},
};

const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn ffmpeg(path: &Path, seek_header: bool, sample_rate: &str) {
    let executable = std::env::var_os("SOUNDSKIP_FFMPEG").unwrap_or_else(|| "ffmpeg".into());
    let output = Command::new(executable)
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "anoisesrc=color=white:sample_rate=44100:seed=42:duration=8",
            "-ar",
            sample_rate,
            "-c:a",
            "libmp3lame",
            "-b:a",
            "128k",
            "-write_xing",
            if seek_header { "1" } else { "0" },
            "-id3v2_version",
            "0",
            "-write_id3v1",
            "0",
            "-y",
        ])
        .arg(path)
        .output()
        .expect("install local ffmpeg with libmp3lame to run ignored fixtures");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn frames(bytes: &[u8]) -> Vec<&[u8]> {
    let mut result = Vec::new();
    let mut offset = 0;
    while offset < bytes.len() {
        assert_eq!(bytes[offset], 0xff);
        assert_eq!(bytes[offset + 1] & 0xfe, 0xfa);
        assert_eq!(bytes[offset + 2] >> 4, 9);
        let size = 144 * 128000 / 44100 + usize::from((bytes[offset + 2] >> 1) & 1);
        result.push(&bytes[offset..offset + size]);
        offset += size;
    }
    result
}

#[test]
#[ignore = "requires local ffmpeg with libmp3lame; generates only synthetic noise"]
fn real_mp3_cli_frame_edits_no_fill_and_late_ambiguity() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("reference.mp3");
    ffmpeg(&path, false, "44100");
    let bytes = fs::read(&path).unwrap();
    let audio = Mp3Audio::read_mp3(&path).unwrap();
    let manifest = mp3::mark_frames(&audio, KEY, 80, 120).unwrap();
    let raw = frames(&bytes);
    let cli = Command::new(env!("CARGO_BIN_EXE_soundskip"))
        .arg("mark")
        .arg(&path)
        .args([
            "--episode",
            KEY,
            "--version",
            "1",
            "--start-frame",
            "80",
            "--end-frame",
            "120",
        ])
        .output()
        .unwrap();
    assert!(
        cli.status.success(),
        "{}",
        String::from_utf8_lossy(&cli.stderr)
    );
    assert_eq!(
        Manifest::from_json(std::str::from_utf8(&cli.stdout).unwrap()).unwrap(),
        manifest
    );
    let annotations = dir.path().join("manifest.json");
    fs::write(&annotations, &cli.stdout).unwrap();
    for (removed, end) in [(10, Some(2612)), (40, None)] {
        let local: Vec<u8> = raw[10..80]
            .iter()
            .chain(raw[80 + removed..].iter())
            .flat_map(|frame| frame.iter().copied())
            .collect();
        let listener = dir.path().join("listener.mp3");
        fs::write(&listener, &local).unwrap();
        let result = mp3::resolve(&Mp3Audio::read_mp3(&listener).unwrap(), KEY, &manifest).unwrap();
        if let Some(end) = end {
            assert_eq!(result.segments.len(), 1);
            assert_eq!(
                (result.segments[0].start_ms, result.segments[0].end_ms),
                (1828, end)
            );
        } else {
            assert!(result.segments.is_empty());
        }
        let cli = Command::new(env!("CARGO_BIN_EXE_soundskip"))
            .arg("resolve")
            .arg(&listener)
            .args(["--episode", KEY, "--annotations"])
            .arg(&annotations)
            .output()
            .unwrap();
        assert!(
            cli.status.success(),
            "{}",
            String::from_utf8_lossy(&cli.stderr)
        );
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&cli.stdout).unwrap(),
            serde_json::to_value(result).unwrap()
        );
    }
    let mut repeated = bytes.clone();
    repeated.extend(raw[72..80].concat());
    let repeated_path = dir.path().join("repeated.mp3");
    fs::write(&repeated_path, repeated).unwrap();
    assert!(matches!(
        mp3::resolve(&Mp3Audio::read_mp3(&repeated_path).unwrap(), KEY, &manifest),
        Err(Error::AmbiguousAnchor { .. })
    ));
    let mut changed = bytes.clone();
    let after_offset: usize = raw[..120].iter().map(|f| f.len()).sum();
    changed[after_offset + 100] ^= 1;
    fs::write(&repeated_path, changed).unwrap();
    assert!(matches!(
        mp3::resolve(&Mp3Audio::read_mp3(&repeated_path).unwrap(), KEY, &manifest),
        Err(Error::MissingAnchor { .. })
    ));
}

#[test]
#[ignore = "requires local ffmpeg with libmp3lame; generates only synthetic noise"]
fn real_mp3_rejects_seek_headers_unsupported_version_and_truncation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("audio.mp3");
    ffmpeg(&path, true, "44100");
    assert!(Mp3Audio::read_mp3(&path).is_err());
    ffmpeg(&path, false, "22050");
    assert!(Mp3Audio::read_mp3(&path).is_err());
    ffmpeg(&path, false, "44100");
    let mut bytes = fs::read(&path).unwrap();
    bytes.pop();
    fs::write(&path, bytes).unwrap();
    assert!(Mp3Audio::read_mp3(&path).is_err());
}
