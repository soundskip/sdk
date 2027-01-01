use sha2::{Digest, Sha256};
use soundskip::{Error, Manifest, PcmAudio, acoustic, identity, mp3};
use wasm_bindgen::prelude::*;

mod streaming;

fn failure(code: &str, message: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(
        &serde_json::json!({ "code": code, "message": message.to_string() }).to_string(),
    )
}

fn core_error(error: Error) -> JsValue {
    let code = match &error {
        Error::InvalidManifest(_) | Error::Json(_) => "INVALID_MANIFEST",
        Error::InvalidAudio(_) | Error::Wav(_) => "INVALID_AUDIO",
        Error::EpisodeMismatch => "EPISODE_MISMATCH",
        Error::MissingAnchor { .. } => "MISSING_ANCHOR",
        Error::AmbiguousAnchor { .. } => "AMBIGUOUS_ANCHOR",
        Error::AnchorOrder(_) => "ANCHOR_ORDER",
        Error::OverlappingSegments => "OVERLAPPING_SEGMENTS",
    };
    failure(code, error)
}

fn integer(value: f64, name: &str) -> Result<u32, JsValue> {
    if !value.is_finite() || value.fract() != 0.0 || !(0.0..=u32::MAX as f64).contains(&value) {
        return Err(failure(
            "INVALID_ARGUMENT",
            format_args!("{name} must be an unsigned 32-bit integer"),
        ));
    }
    Ok(value as u32)
}

fn manifest(json: &str) -> Result<Manifest, JsValue> {
    let manifest = Manifest::from_json(json).map_err(core_error)?;
    if manifest.version != 1 {
        return Err(failure("INVALID_MANIFEST", "expected version 1"));
    }
    Ok(manifest)
}

fn json(value: &impl serde::Serialize) -> Result<String, JsValue> {
    serde_json::to_string(value).map_err(|error| failure("INTERNAL", error))
}

#[wasm_bindgen(js_name = podcastKey)]
pub fn podcast_key(kind: &str, identifier: &str) -> Result<String, JsValue> {
    identity::podcast_key(kind, identifier).map_err(|error| failure("INVALID_IDENTITY", error))
}

#[wasm_bindgen(js_name = episodeKey)]
pub fn episode_key(podcast_key: &str, guid: &str) -> Result<String, JsValue> {
    identity::episode_key(podcast_key, guid).map_err(|error| failure("INVALID_IDENTITY", error))
}

/// Hashes every supplied rendition byte, including metadata, without decoding.
#[wasm_bindgen(js_name = renditionId)]
pub fn rendition_id(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[wasm_bindgen(js_name = validateManifest)]
pub fn validate_manifest(input: &str) -> Result<String, JsValue> {
    json(&manifest(input)?)
}

/// Input samples must already be signed i16, mono, 8000 Hz.
#[wasm_bindgen(js_name = markPcm)]
pub fn mark_pcm(
    samples: &[i16],
    episode_key: &str,
    start_ms: f64,
    end_ms: f64,
) -> Result<String, JsValue> {
    let start_ms = integer(start_ms, "startMs")?;
    let end_ms = integer(end_ms, "endMs")?;
    let audio = PcmAudio::from_samples(samples);
    let manifest =
        soundskip::mark_pcm_v1(&audio, episode_key, start_ms, end_ms).map_err(core_error)?;
    // PCM marking alone does not check uniqueness in the reference rendition.
    soundskip::resolve(&audio, episode_key, &manifest).map_err(core_error)?;
    json(&manifest)
}

#[wasm_bindgen(js_name = resolvePcm)]
pub fn resolve_pcm(samples: &[i16], episode_key: &str, input: &str) -> Result<String, JsValue> {
    let manifest = manifest(input)?;
    let audio = PcmAudio::from_samples(samples);
    json(&soundskip::resolve(&audio, episode_key, &manifest).map_err(core_error)?)
}

/// Milliseconds use the encoded MPEG frame clock, not decoded playback time.
#[wasm_bindgen(js_name = markMp3)]
pub fn mark_mp3(
    bytes: &[u8],
    episode_key: &str,
    start_ms: f64,
    end_ms: f64,
) -> Result<String, JsValue> {
    let start_ms = integer(start_ms, "startMs")?;
    let end_ms = integer(end_ms, "endMs")?;
    let audio = mp3::Mp3Audio::from_bytes(bytes).map_err(core_error)?;
    json(&mp3::mark(&audio, episode_key, start_ms, end_ms).map_err(core_error)?)
}

/// Frame indices delimit a half-open interval and require eight adjacent frames.
#[wasm_bindgen(js_name = markMp3Frames)]
pub fn mark_mp3_frames(
    bytes: &[u8],
    episode_key: &str,
    start_frame: f64,
    end_frame: f64,
) -> Result<String, JsValue> {
    let start_frame = integer(start_frame, "startFrame")? as usize;
    let end_frame = integer(end_frame, "endFrame")? as usize;
    let audio = mp3::Mp3Audio::from_bytes(bytes).map_err(core_error)?;
    json(&mp3::mark_frames(&audio, episode_key, start_frame, end_frame).map_err(core_error)?)
}

#[wasm_bindgen(js_name = resolveMp3)]
pub fn resolve_mp3(bytes: &[u8], episode_key: &str, input: &str) -> Result<String, JsValue> {
    let manifest = manifest(input)?;
    let audio = mp3::Mp3Audio::from_bytes(bytes).map_err(core_error)?;
    json(&mp3::resolve(&audio, episode_key, &manifest).map_err(core_error)?)
}

fn acoustic_error(error: acoustic::Error) -> JsValue {
    failure("INVALID_ACOUSTIC_DATA", error)
}

/// Local document, separate from v1; boundaries use decoded mono 8000 Hz samples.
#[wasm_bindgen(js_name = markAcousticPcm)]
pub fn mark_acoustic_pcm(
    samples: &[i16],
    start_sample: f64,
    end_sample: f64,
    include_inside: bool,
) -> Result<String, JsValue> {
    let mut marker = acoustic::Marker::new(
        u64::from(integer(start_sample, "startSample")?),
        u64::from(integer(end_sample, "endSample")?),
        include_inside,
    )
    .map_err(acoustic_error)?;
    let mut fingerprinter = acoustic::Fingerprinter::new();
    for block in samples.chunks(262_144) {
        marker
            .push(&fingerprinter.push(block).map_err(acoustic_error)?)
            .map_err(acoustic_error)?;
    }
    marker
        .push(&fingerprinter.finish())
        .map_err(acoustic_error)?;
    marker
        .finish()
        .and_then(|document| document.to_json())
        .map_err(acoustic_error)
}

fn match_evidence(evidence: &acoustic::MatchEvidence) -> serde_json::Value {
    serde_json::json!({
        "bestSimilarity": evidence.best_similarity,
        "runnerUpSimilarity": evidence.runner_up_similarity,
        "unique": evidence.unique,
        "frame": evidence.frame,
    })
}

#[wasm_bindgen(js_name = resolveAcousticPcm)]
pub fn resolve_acoustic_pcm(
    samples: &[i16],
    input: &str,
    min_similarity: Option<f64>,
    min_margin: Option<f64>,
    require_known_inside: Option<bool>,
) -> Result<String, JsValue> {
    let defaults = acoustic::Policy::default();
    let policy = acoustic::Policy {
        min_similarity: min_similarity.unwrap_or(defaults.min_similarity),
        min_margin: min_margin.unwrap_or(defaults.min_margin),
        require_known_inside: require_known_inside.unwrap_or(defaults.require_known_inside),
    };
    let document = acoustic::AnchorDocument::from_json(input).map_err(acoustic_error)?;
    let mut scanner = acoustic::Scanner::new(document, policy).map_err(acoustic_error)?;
    let mut fingerprinter = acoustic::Fingerprinter::new();
    for block in samples.chunks(262_144) {
        scanner
            .push(&fingerprinter.push(block).map_err(acoustic_error)?)
            .map_err(acoustic_error)?;
    }
    scanner
        .push(&fingerprinter.finish())
        .map_err(acoustic_error)?;
    let result = scanner.finish().map_err(acoustic_error)?;
    let gap = match result.gap {
        acoustic::GapEvidence::KnownMarkedAudio => "known-marked-audio",
        acoustic::GapEvidence::Unknown => "unknown",
        acoustic::GapEvidence::Removed => "removed",
    };
    let withheld = result.withheld.map(|reason| match reason {
        acoustic::Withheld::MissingOrAmbiguousBoundary => "missing-or-ambiguous-boundary",
        acoustic::Withheld::BoundaryOrder => "boundary-order",
        acoustic::Withheld::UnknownGap => "unknown-gap",
    });
    json(&serde_json::json!({
        "algorithm": acoustic::ALGORITHM,
        "clock": result.clock,
        "evidence": "local-spectral-anchors",
        "before": match_evidence(&result.before),
        "after": match_evidence(&result.after),
        "inside": result.inside.as_ref().map(match_evidence),
        "gap": gap,
        "withheld": withheld,
        "totalSamples": result.total_samples,
        "interval": result.interval.map(|interval| serde_json::json!({
            "startSample": interval.start_sample,
            "endSample": interval.end_sample,
            "uncertaintySamples": interval.uncertainty_samples,
        })),
    }))
}
