//! Local podcast matching for experimental Soundskip v0 and v1.
//!
//! Use [`stream`] for incremental exact matching. The separate [`acoustic`] profile
//! checks for known audio inside a break by default. Neither method authorizes a skip.
//! Enable the `player` feature for file decoding, progress and metadata lookup.

pub mod acoustic;
pub mod alignment;
pub mod cache;
#[cfg(feature = "client")]
pub mod client;
pub mod identity;
#[cfg(feature = "media")]
pub mod media;
pub mod mp3;
#[cfg(feature = "player")]
pub mod player;
pub mod stream;
pub mod variants;

use std::{collections::HashMap, path::Path};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

pub const ALGORITHM: &str = "pcm8k-sha256-v0";
pub const MP3_ALGORITHM: &str = "mp3-frames-sha256-v1";
pub const MAX_MANIFEST_BYTES: usize = 1_048_576;
pub const MAX_SEGMENTS: usize = 1024;
pub const MAX_TIME_MS: u32 = 86_400_000;
const BYTES_PER_MS: usize = 16;
const ANCHOR_BYTES: usize = 16_000;
const GRID_BYTES: usize = 160;

#[derive(Debug, Error)]
pub enum Error {
    #[error("invalid annotations: {0}")]
    InvalidManifest(String),
    #[error("invalid audio: {0}")]
    InvalidAudio(String),
    #[error("WAV: {0}")]
    Wav(#[from] hound::Error),
    #[error("JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("episode key does not match annotations")]
    EpisodeMismatch,
    #[error("segment {segment}: missing {side} anchor")]
    MissingAnchor { segment: usize, side: &'static str },
    #[error("segment {segment}: ambiguous {side} anchor")]
    AmbiguousAnchor { segment: usize, side: &'static str },
    #[error("segment {0}: anchors overlap or are reversed")]
    AnchorOrder(usize),
    #[error("resolved segments overlap")]
    OverlappingSegments,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Manifest {
    pub version: u32,
    pub episode_key: String,
    pub segments: Vec<Segment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Segment {
    pub category: String,
    pub start_ms: u32,
    pub end_ms: u32,
    pub algorithm: String,
    pub before: String,
    pub after: String,
}

impl Manifest {
    /// Rejects unknown/duplicate fields, non-integer numbers, and invalid wire values.
    pub fn from_json(json: &str) -> Result<Self, Error> {
        if json.len() > MAX_MANIFEST_BYTES {
            return Err(invalid("manifest exceeds 1 MiB"));
        }
        let shape: serde_json::Value = serde_json::from_str(json)?;
        if !shape.is_object() {
            return Err(invalid("manifest must be an object"));
        }
        if let Some(segments) = shape.get("segments").and_then(serde_json::Value::as_array)
            && segments.iter().any(|segment| !segment.is_object())
        {
            return Err(invalid("segments must contain objects"));
        }
        // Deserialize the original JSON, not the Value, to preserve duplicate-key rejection.
        let manifest: Self = serde_json::from_str(json)?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Also required after constructing or changing the public fields directly.
    pub fn validate(&self) -> Result<(), Error> {
        validate_versioned_key(self.version, &self.episode_key)?;
        if self.segments.len() > MAX_SEGMENTS {
            return Err(invalid("too many segments (maximum 1024)"));
        }
        let algorithm = self.segments.first().map(|s| s.algorithm.as_str());
        for segment in &self.segments {
            if segment.category != "sponsor" {
                return Err(invalid("category must be sponsor"));
            }
            if Some(segment.algorithm.as_str()) != algorithm {
                return Err(invalid("all segments must use the same algorithm"));
            }
            match segment.algorithm.as_str() {
                ALGORITHM => validate_times(segment.start_ms, segment.end_ms)?,
                MP3_ALGORITHM if self.version == 1 => {
                    if segment.start_ms < 1
                        || segment.end_ms <= segment.start_ms
                        || segment.end_ms > MAX_TIME_MS
                    {
                        return Err(invalid(
                            "times must satisfy 1 <= startMs < endMs <= 86400000",
                        ));
                    }
                }
                _ => return Err(invalid("unsupported algorithm")),
            }
            decode_digest(&segment.before)?;
            decode_digest(&segment.after)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Resolution {
    pub version: u32,
    pub episode_key: String,
    pub segments: Vec<LocalSegment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalSegment {
    pub category: String,
    pub start_ms: u32,
    pub end_ms: u32,
}

/// Unchanged signed 16-bit, little-endian, mono 8 kHz PCM, held in memory.
#[derive(Debug, Clone)]
pub struct PcmAudio {
    bytes: Vec<u8>,
}

impl PcmAudio {
    /// Rejects WAVs requiring resampling, channel mixing, or bit-depth conversion.
    pub fn read_wav(path: impl AsRef<Path>) -> Result<Self, Error> {
        let mut reader = hound::WavReader::open(path)?;
        let spec = reader.spec();
        if spec.channels != 1
            || spec.sample_rate != 8_000
            || spec.bits_per_sample != 16
            || spec.sample_format != hound::SampleFormat::Int
        {
            return Err(Error::InvalidAudio(
                "expected signed 16-bit mono 8000 Hz PCM WAV".into(),
            ));
        }
        let mut bytes = Vec::new();
        for sample in reader.samples::<i16>() {
            bytes.extend_from_slice(&sample?.to_le_bytes());
        }
        Ok(Self { bytes })
    }

    /// Samples must already be mono at 8 kHz; this does not convert audio.
    pub fn from_samples(samples: &[i16]) -> Self {
        Self {
            bytes: samples
                .iter()
                .flat_map(|sample| sample.to_le_bytes())
                .collect(),
        }
    }
}

pub fn validate_episode_key(key: &str) -> Result<(), Error> {
    let bytes = key.as_bytes();
    if bytes.is_empty()
        || bytes.len() > 64
        || !bytes[0].is_ascii_lowercase() && !bytes[0].is_ascii_digit()
        || !bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-')
    {
        return Err(invalid("episode key must match [a-z0-9][a-z0-9_-]{0,63}"));
    }
    Ok(())
}

fn validate_versioned_key(version: u32, key: &str) -> Result<(), Error> {
    match version {
        0 => validate_episode_key(key),
        1 => decode_digest(key).map(|_| ()),
        _ => Err(invalid("version must be 0 or 1")),
    }
}

/// Marks one sponsor interval using the adjacent one-second PCM windows.
pub fn mark(
    audio: &PcmAudio,
    episode_key: &str,
    start_ms: u32,
    end_ms: u32,
) -> Result<Manifest, Error> {
    validate_episode_key(episode_key)?;
    validate_times(start_ms, end_ms)?;
    let start = start_ms as usize * BYTES_PER_MS;
    let end = end_ms as usize * BYTES_PER_MS;
    if end + ANCHOR_BYTES > audio.bytes.len() {
        return Err(Error::InvalidAudio(
            "interval must have one second of audio before and after it".into(),
        ));
    }
    Ok(Manifest {
        version: 0,
        episode_key: episode_key.into(),
        segments: vec![Segment {
            category: "sponsor".into(),
            start_ms,
            end_ms,
            algorithm: ALGORITHM.into(),
            before: digest_hex(&audio.bytes[start - ANCHOR_BYTES..start]),
            after: digest_hex(&audio.bytes[end..end + ANCHOR_BYTES]),
        }],
    })
}

/// Marks PCM with v0 anchors and the strict v1 episode identity.
pub fn mark_pcm_v1(
    audio: &PcmAudio,
    episode_key: &str,
    start_ms: u32,
    end_ms: u32,
) -> Result<Manifest, Error> {
    validate_versioned_key(1, episode_key)?;
    let mut manifest = mark(audio, episode_key, start_ms, end_ms)?;
    manifest.version = 1;
    manifest.validate()?;
    Ok(manifest)
}

#[derive(Debug, Default, Clone, Copy)]
enum Match {
    #[default]
    Missing,
    Unique(usize),
    Ambiguous,
}

/// Resolves all segments or fails, without using reference times as a fallback.
/// Zero-length local gaps are omitted. Returned intervals are sorted by local time.
pub fn resolve(
    audio: &PcmAudio,
    episode_key: &str,
    manifest: &Manifest,
) -> Result<Resolution, Error> {
    manifest.validate()?;
    validate_versioned_key(manifest.version, episode_key)?;
    if manifest.segments.iter().any(|s| s.algorithm != ALGORITHM) {
        return Err(invalid("PCM resolver requires PCM anchors"));
    }
    if episode_key != manifest.episode_key {
        return Err(Error::EpisodeMismatch);
    }

    let mut matches: HashMap<[u8; 32], Match> = HashMap::new();
    for segment in &manifest.segments {
        matches.entry(decode_digest(&segment.before)?).or_default();
        matches.entry(decode_digest(&segment.after)?).or_default();
    }
    if !matches.is_empty() {
        for (index, window) in audio
            .bytes
            .windows(ANCHOR_BYTES)
            .step_by(GRID_BYTES)
            .enumerate()
        {
            let hash: [u8; 32] = Sha256::digest(window).into();
            if let Some(found) = matches.get_mut(&hash) {
                *found = match found {
                    Match::Missing => Match::Unique(index * GRID_BYTES),
                    _ => Match::Ambiguous,
                };
            }
        }
    }

    let mut intervals = Vec::new();
    for (index, segment) in manifest.segments.iter().enumerate() {
        let start = unique_match(&matches, &segment.before, index, "before")? + ANCHOR_BYTES;
        let end = unique_match(&matches, &segment.after, index, "after")?;
        if end < start {
            return Err(Error::AnchorOrder(index));
        }
        let start_ms = start / BYTES_PER_MS;
        let end_ms = end / BYTES_PER_MS;
        if end_ms > MAX_TIME_MS as usize {
            return Err(Error::InvalidAudio(
                "local boundary exceeds 24 hours".into(),
            ));
        }
        intervals.push(LocalSegment {
            category: "sponsor".into(),
            start_ms: start_ms as u32,
            end_ms: end_ms as u32,
        });
    }
    intervals.retain(|s| s.start_ms != s.end_ms);
    intervals.sort_by_key(|s| (s.start_ms, s.end_ms));
    if intervals
        .windows(2)
        .any(|pair| pair[0].end_ms > pair[1].start_ms)
    {
        return Err(Error::OverlappingSegments);
    }
    Ok(Resolution {
        version: manifest.version,
        episode_key: episode_key.into(),
        segments: intervals,
    })
}

fn unique_match(
    matches: &HashMap<[u8; 32], Match>,
    digest: &str,
    segment: usize,
    side: &'static str,
) -> Result<usize, Error> {
    match matches.get(&decode_digest(digest)?) {
        Some(Match::Unique(offset)) => Ok(*offset),
        Some(Match::Ambiguous) => Err(Error::AmbiguousAnchor { segment, side }),
        _ => Err(Error::MissingAnchor { segment, side }),
    }
}

fn invalid(message: &str) -> Error {
    Error::InvalidManifest(message.into())
}

fn validate_times(start: u32, end: u32) -> Result<(), Error> {
    if start < 1_000
        || end <= start
        || end > MAX_TIME_MS
        || !start.is_multiple_of(10)
        || !end.is_multiple_of(10)
    {
        return Err(invalid(
            "times must be 10 ms integers with 1000 <= startMs < endMs <= 86400000",
        ));
    }
    Ok(())
}

fn decode_digest(value: &str) -> Result<[u8; 32], Error> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(invalid("digests must be 64 lowercase hex characters"));
    }
    let mut result = [0; 32];
    for (index, byte) in result.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[index * 2..index * 2 + 2], 16)
            .map_err(|_| invalid("invalid digest"))?;
    }
    Ok(result)
}

fn digest_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
