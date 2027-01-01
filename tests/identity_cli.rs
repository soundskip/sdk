use std::process::Command;

#[test]
fn identity_cli_uses_exact_inputs_and_optional_file_digest() {
    let dir = tempfile::tempdir().unwrap();
    let audio = dir.path().join("bytes");
    std::fs::write(&audio, b"abc").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_soundskip"))
        .args([
            "identity",
            "--kind",
            "guid",
            "--podcast",
            "550e8400-e29b-41d4-a716-446655440000",
            "--guid",
            "ep-1",
            "--audio",
        ])
        .arg(&audio)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        value["renditionId"],
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        value["podcastKey"],
        "afb1442c28eb9c47bf841d58529be175f189b075c691b84b60325fb9e63839b4"
    );
    assert_eq!(
        value["episodeKey"],
        "0d8bc7f01150e89917e8e0e4de6cc4b425cf8780e0aa27a6866a5d8eeee0ca56"
    );
    let invalid = Command::new(env!("CARGO_BIN_EXE_soundskip"))
        .args([
            "identity",
            "--kind",
            "guid",
            "--podcast",
            "",
            "--guid",
            "ep-1",
        ])
        .output()
        .unwrap();
    assert!(!invalid.status.success());
    assert!(invalid.stdout.is_empty());
}
