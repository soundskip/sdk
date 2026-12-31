mod common;

use common::{audio, fixture};
use serde_json::{Value, json};
use soundskip::{MAX_TIME_MS, Manifest, resolve, validate_episode_key};

const JSON: &str = include_str!("../examples/demo.json");

#[test]
fn validates_opaque_episode_keys() {
    for key in ["a", "0", "demo", "a_-9", &"a".repeat(64)] {
        validate_episode_key(key).unwrap();
    }
    for key in [
        "",
        "Demo",
        "_demo",
        "-demo",
        "é",
        "demo/one",
        "demo.one",
        "a b",
        "a\n",
        &"a".repeat(65),
    ] {
        assert!(validate_episode_key(key).is_err(), "{key:?}");
    }
}

#[test]
fn requires_every_field_and_rejects_unknown_fields() {
    let valid: Value = serde_json::from_str(JSON).unwrap();
    for key in ["version", "episodeKey", "segments"] {
        let mut value = valid.clone();
        value.as_object_mut().unwrap().remove(key);
        assert!(
            Manifest::from_json(&value.to_string()).is_err(),
            "missing {key}"
        );
    }
    for key in [
        "category",
        "startMs",
        "endMs",
        "algorithm",
        "before",
        "after",
    ] {
        let mut value = valid.clone();
        value["segments"][0].as_object_mut().unwrap().remove(key);
        assert!(
            Manifest::from_json(&value.to_string()).is_err(),
            "missing {key}"
        );
    }
    let mut value = valid.clone();
    value["extra"] = json!(true);
    assert!(Manifest::from_json(&value.to_string()).is_err());
    let mut value = valid;
    value["segments"][0]["extra"] = json!(true);
    assert!(Manifest::from_json(&value.to_string()).is_err());
}

#[test]
fn rejects_positional_manifest_arrays() {
    let valid: Value = serde_json::from_str(JSON).unwrap();
    for segments in [valid["segments"].clone(), json!([])] {
        let positional_manifest = json!([0, "demo", segments]);
        assert!(Manifest::from_json(&positional_manifest.to_string()).is_err());
    }
}

#[test]
fn rejects_positional_segment_arrays() {
    let valid: Value = serde_json::from_str(JSON).unwrap();
    let segment = &valid["segments"][0];
    let mut positional_segment = valid.clone();
    positional_segment["segments"][0] = json!([
        segment["category"],
        segment["startMs"],
        segment["endMs"],
        segment["algorithm"],
        segment["before"],
        segment["after"],
    ]);
    assert!(Manifest::from_json(&positional_segment.to_string()).is_err());
}

#[test]
fn rejects_duplicate_keys_at_both_object_levels() {
    let valid: Value = serde_json::from_str(JSON).unwrap();
    let object = JSON.trim().strip_suffix('}').unwrap();
    for key in ["version", "episodeKey", "segments"] {
        let duplicate = format!("{object},\"{key}\":{}}}", valid[key]);
        assert!(Manifest::from_json(&duplicate).is_err(), "duplicate {key}");
    }
    let segment = valid["segments"][0].to_string();
    let object = segment.strip_suffix('}').unwrap();
    for key in [
        "category",
        "startMs",
        "endMs",
        "algorithm",
        "before",
        "after",
    ] {
        let duplicate = format!("{object},\"{key}\":{}}}", valid["segments"][0][key]);
        let manifest =
            format!("{{\"version\":0,\"episodeKey\":\"demo\",\"segments\":[{duplicate}]}}");
        assert!(Manifest::from_json(&manifest).is_err(), "duplicate {key}");
    }
    let escaped = JSON.replace("\"version\":0", "\"version\":0,\"ver\\u0073ion\":0");
    assert!(Manifest::from_json(&escaped).is_err());
}

#[test]
fn rejects_fractions_exponents_negative_and_non_numeric_integer_fields() {
    for (field, original) in [("version", "0"), ("startMs", "2000"), ("endMs", "4000")] {
        for replacement in [
            "0.0",
            "2e3",
            "2E3",
            "-0",
            "-1",
            "null",
            "true",
            "\"2000\"",
            "4294967296",
            "18446744073709551616",
        ] {
            let invalid = JSON.replace(
                &format!("\"{field}\":{original}"),
                &format!("\"{field}\":{replacement}"),
            );
            assert!(
                Manifest::from_json(&invalid).is_err(),
                "{field}: {replacement}"
            );
        }
    }
}

#[test]
fn enforces_v0_values_and_shapes() {
    let valid: Value = serde_json::from_str(JSON).unwrap();
    for (field, bad) in [
        ("category", json!("ad")),
        ("algorithm", json!("sha256")),
        ("before", json!(fixture().segments[0].before.to_uppercase())),
        ("before", json!("a".repeat(63))),
        ("after", json!("g".repeat(64))),
        ("after", json!("é".repeat(32))),
        ("after", Value::Null),
        ("startMs", json!(990)),
        ("startMs", json!(2001)),
        ("endMs", json!(4001)),
        ("endMs", json!(2000)),
        ("endMs", json!(1990)),
        ("endMs", json!(MAX_TIME_MS + 10)),
    ] {
        let mut value = valid.clone();
        value["segments"][0][field] = bad;
        assert!(Manifest::from_json(&value.to_string()).is_err(), "{value}");
    }
    for (field, bad) in [
        ("version", json!(1)),
        ("episodeKey", json!("Demo")),
        ("segments", Value::Null),
        ("segments", json!({})),
    ] {
        let mut value = valid.clone();
        value[field] = bad;
        assert!(Manifest::from_json(&value.to_string()).is_err(), "{value}");
    }
    for invalid in [
        "",
        "null",
        "[]",
        "{}",
        &format!("{JSON}{{}}"),
        &JSON.replace("2000", "02000"),
    ] {
        assert!(Manifest::from_json(invalid).is_err());
    }
}

#[test]
fn accepts_empty_segments_and_inclusive_time_limits() {
    let empty = Manifest::from_json(r#"{"version":0,"episodeKey":"demo","segments":[]}"#).unwrap();
    assert!(empty.segments.is_empty());
    let mut manifest = fixture();
    manifest.segments[0].start_ms = 1_000;
    manifest.segments[0].end_ms = MAX_TIME_MS;
    manifest.validate().unwrap();
}

#[test]
fn resolve_revalidates_publicly_constructed_manifests() {
    let mut manifest = fixture();
    manifest.segments[0].algorithm = "unsupported".into();
    assert!(resolve(&audio(1_000, 2_000), "demo", &manifest).is_err());
    let mut manifest = fixture();
    manifest.segments[0].before = "invalid".into();
    assert!(resolve(&audio(1_000, 2_000), "demo", &manifest).is_err());
}
