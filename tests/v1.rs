mod common;

use soundskip::{Manifest, resolve};

const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

#[test]
fn v1_pcm_keeps_v0_audio_rules_with_strict_identity() {
    let audio = common::audio(1_000, 2_000);
    let mut manifest = soundskip::mark_pcm_v1(&audio, KEY, 2000, 4000).unwrap();
    manifest.validate().unwrap();
    let result = resolve(&audio, KEY, &manifest).unwrap();
    assert_eq!(result.version, 1);
    assert_eq!(result.segments[0].start_ms, 2000);
    manifest.episode_key = "demo".into();
    assert!(manifest.validate().is_err());
}

#[test]
fn v1_mp3_requires_homogeneous_algorithms_and_integer_clock_range() {
    let mut manifest = common::fixture();
    manifest.version = 1;
    manifest.episode_key = KEY.into();
    manifest.segments[0].algorithm = "mp3-frames-sha256-v1".into();
    manifest.segments[0].start_ms = 1;
    manifest.segments[0].end_ms = 27;
    manifest.validate().unwrap();
    assert!(Manifest::from_json(&serde_json::to_string(&manifest).unwrap()).is_ok());
    let mut pcm = manifest.segments[0].clone();
    pcm.algorithm = "pcm8k-sha256-v0".into();
    pcm.start_ms = 2000;
    pcm.end_ms = 4000;
    manifest.segments.push(pcm);
    assert!(manifest.validate().is_err());
    manifest.segments.pop();
    manifest.version = 0;
    assert!(manifest.validate().is_err());
}

#[test]
fn v1_rejects_duplicate_fields_noninteger_times_and_excess_resources() {
    let mut manifest = common::fixture();
    manifest.version = 1;
    manifest.episode_key = KEY.into();
    let json = serde_json::to_string(&manifest).unwrap();
    for invalid in [
        json.replace("\"version\":1", "\"version\":1,\"version\":1"),
        json.replace("\"startMs\":2000", "\"startMs\":2e3"),
        json.replace("\"startMs\":2000", "\"startMs\":2000.0"),
        json.replace("\"startMs\":2000", "\"startMs\":-0"),
        json.replace(
            "\"category\":\"sponsor\"",
            "\"category\":\"sponsor\",\"category\":\"sponsor\"",
        ),
    ] {
        assert!(Manifest::from_json(&invalid).is_err());
    }
    assert!(Manifest::from_json(&" ".repeat(soundskip::MAX_MANIFEST_BYTES + 1)).is_err());
    manifest.segments = vec![manifest.segments[0].clone(); soundskip::MAX_SEGMENTS + 1];
    assert!(manifest.validate().is_err());
}

#[test]
fn v1_rejects_non_hex_identity_and_revalidates_audio_algorithm() {
    let mut manifest = common::fixture();
    manifest.version = 1;
    for key in ["demo", &"A".repeat(64), &"g".repeat(64), &"0".repeat(63)] {
        manifest.episode_key = key.into();
        assert!(manifest.validate().is_err());
    }
    manifest.episode_key = KEY.into();
    manifest.segments[0].algorithm = "mp3-frames-sha256-v1".into();
    assert!(resolve(&common::audio(1000, 2000), KEY, &manifest).is_err());
}
