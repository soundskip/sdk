mod common;

use std::process::Command;

const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

#[test]
fn v1_pcm_mark_and_resolve_preserve_existing_pcm_rules() {
    let dir = tempfile::tempdir().unwrap();
    let audio = dir.path().join("audio.dat");
    common::write_wav(&audio, &common::samples(1000, 2000));
    let annotations = dir.path().join("annotations.json");
    let output = Command::new(env!("CARGO_BIN_EXE_soundskip"))
        .arg("mark")
        .arg(&audio)
        .args([
            "--episode",
            KEY,
            "--version",
            "1",
            "--start-ms",
            "2000",
            "--end-ms",
            "4000",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let manifest =
        soundskip::Manifest::from_json(std::str::from_utf8(&output.stdout).unwrap()).unwrap();
    assert_eq!(manifest.version, 1);
    assert_eq!(manifest.segments[0].algorithm, soundskip::ALGORITHM);
    std::fs::write(&annotations, &output.stdout).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_soundskip"))
        .arg("resolve")
        .arg(&audio)
        .args(["--episode", KEY, "--annotations"])
        .arg(&annotations)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["version"], 1);
    assert_eq!(result["segments"][0]["startMs"], 2000);
}

#[test]
fn invalid_v1_cli_never_prints_partial_results() {
    let dir = tempfile::tempdir().unwrap();
    let audio = dir.path().join("invalid.mp3");
    std::fs::write(&audio, b"malicious invalid audio").unwrap();
    for args in [
        vec![
            "--episode",
            KEY,
            "--version",
            "1",
            "--start-ms",
            "209",
            "--end-ms",
            "522",
        ],
        vec!["--episode", KEY, "--start-frame", "8", "--end-frame", "20"],
        vec![
            "--episode",
            KEY,
            "--version",
            "2",
            "--start-frame",
            "8",
            "--end-frame",
            "20",
        ],
        vec![
            "--episode",
            KEY,
            "--version",
            "1",
            "--start-ms",
            "209",
            "--end-ms",
            "522",
            "--start-frame",
            "8",
            "--end-frame",
            "20",
        ],
        vec!["--episode", KEY, "--version", "1", "--start-frame", "8"],
        vec!["--episode", KEY, "--version", "1"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_soundskip"))
            .arg("mark")
            .arg(&audio)
            .args(args)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
    }
}
