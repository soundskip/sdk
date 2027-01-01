//! Local matching. Results describe candidate gaps, never playback actions.

mod playback;
pub use playback::*;

use std::sync::Arc;

uniffi::setup_scaffolding!();

#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum PodcastIdentityKind {
    Guid,
    Feed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AnchorSide {
    Before,
    After,
}

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum MobileError {
    #[error("invalid input: {detail}")]
    InvalidInput { detail: String },
    #[error("invalid annotation: {detail}")]
    InvalidAnnotation { detail: String },
    #[error("invalid audio: {detail}")]
    InvalidAudio { detail: String },
    #[error("local file: {detail}")]
    Io { detail: String },
    #[error("episode identity mismatch")]
    EpisodeMismatch,
    #[error("segment {segment}: missing {side:?} anchor")]
    MissingAnchor { segment: u32, side: AnchorSide },
    #[error("segment {segment}: ambiguous {side:?} anchor")]
    AmbiguousAnchor { segment: u32, side: AnchorSide },
    #[error("segment {segment}: reversed or overlapping anchors")]
    AnchorOrder { segment: u32 },
    #[error("resolved intervals overlap")]
    OverlappingSegments,
    #[error("playback cancelled")]
    Cancelled,
    #[error("input completeness is unverified")]
    UnverifiedCompletion,
    #[error("invalid local acoustic data: {detail}")]
    InvalidAcoustic { detail: String },
}

impl From<soundskip::Error> for MobileError {
    fn from(error: soundskip::Error) -> Self {
        use soundskip::Error;
        let side = |value| match value {
            "before" => AnchorSide::Before,
            _ => AnchorSide::After,
        };
        match error {
            Error::InvalidManifest(detail) => Self::InvalidAnnotation { detail },
            Error::InvalidAudio(detail) => Self::InvalidAudio { detail },
            Error::Wav(error) => Self::InvalidAudio {
                detail: error.to_string(),
            },
            Error::Json(error) => Self::InvalidAnnotation {
                detail: error.to_string(),
            },
            Error::EpisodeMismatch => Self::EpisodeMismatch,
            Error::MissingAnchor { segment, side: s } => Self::MissingAnchor {
                segment: segment as u32,
                side: side(s),
            },
            Error::AmbiguousAnchor { segment, side: s } => Self::AmbiguousAnchor {
                segment: segment as u32,
                side: side(s),
            },
            Error::AnchorOrder(segment) => Self::AnchorOrder {
                segment: segment as u32,
            },
            Error::OverlappingSegments => Self::OverlappingSegments,
        }
    }
}

impl From<soundskip::identity::IdentityError> for MobileError {
    fn from(error: soundskip::identity::IdentityError) -> Self {
        match error {
            soundskip::identity::IdentityError::InvalidInput { .. } => Self::InvalidInput {
                detail: error.to_string(),
            },
            soundskip::identity::IdentityError::Io(error) => Self::Io {
                detail: error.to_string(),
            },
        }
    }
}

#[uniffi::export]
pub fn podcast_key(kind: PodcastIdentityKind, identifier: String) -> Result<String, MobileError> {
    Ok(soundskip::identity::podcast_key(
        match kind {
            PodcastIdentityKind::Guid => "guid",
            PodcastIdentityKind::Feed => "feed",
        },
        &identifier,
    )?)
}

#[uniffi::export]
pub fn episode_key(podcast_key: String, guid: String) -> Result<String, MobileError> {
    Ok(soundskip::identity::episode_key(&podcast_key, &guid)?)
}

/// Hashes every file byte locally; callers must keep the file stable during the call.
#[uniffi::export]
pub fn rendition_id(path: String) -> Result<String, MobileError> {
    Ok(soundskip::identity::rendition_id(path)?)
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MarkRequest {
    pub episode_key: String,
    pub start_ms: u32,
    pub end_ms: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Clock {
    Pcm8Khz,
    EncodedMp3Frames,
    DecodedPcm8Khz,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Evidence {
    ExactWholeRenditionUniqueAnchors,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CandidateInterval {
    pub category: String,
    pub start_ms: u32,
    pub end_ms: u32,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ExactResolution {
    pub episode_key: String,
    pub clock: Clock,
    pub evidence: Evidence,
    pub intervals: Vec<CandidateInterval>,
}

impl ExactResolution {
    fn from_core(result: soundskip::Resolution, clock: Clock) -> Self {
        Self {
            episode_key: result.episode_key,
            clock,
            evidence: Evidence::ExactWholeRenditionUniqueAnchors,
            intervals: result
                .segments
                .into_iter()
                .map(|segment| CandidateInterval {
                    category: segment.category,
                    start_ms: segment.start_ms,
                    end_ms: segment.end_ms,
                })
                .collect(),
        }
    }
}

#[derive(Debug, uniffi::Object)]
pub struct Annotation {
    manifest: soundskip::Manifest,
}

#[uniffi::export]
impl Annotation {
    /// Parses strict v1 wire JSON, including duplicate-field and resource checks.
    #[uniffi::constructor]
    pub fn from_json(json: String) -> Result<Arc<Self>, MobileError> {
        let manifest = soundskip::Manifest::from_json(&json)?;
        if manifest.version != 1 {
            return Err(MobileError::InvalidAnnotation {
                detail: "mobile bindings require version 1".into(),
            });
        }
        Ok(Arc::new(Self { manifest }))
    }

    pub fn to_json(&self) -> Result<String, MobileError> {
        serde_json::to_string(&self.manifest).map_err(|error| MobileError::InvalidAnnotation {
            detail: error.to_string(),
        })
    }

    pub fn episode_key(&self) -> String {
        self.manifest.episode_key.clone()
    }
}

#[derive(Debug, uniffi::Object)]
pub struct PcmAudio {
    audio: soundskip::PcmAudio,
}

#[uniffi::export]
impl PcmAudio {
    /// Samples must already be signed i16 mono 8000 Hz. No decoding or resampling occurs.
    #[uniffi::constructor]
    pub fn from_samples(samples: Vec<i16>) -> Arc<Self> {
        Arc::new(Self {
            audio: soundskip::PcmAudio::from_samples(&samples),
        })
    }

    /// Requires a regular PCM WAV file, signed i16 mono 8000 Hz.
    #[uniffi::constructor]
    pub fn from_wav(path: String) -> Result<Arc<Self>, MobileError> {
        let metadata = std::fs::metadata(&path).map_err(|error| MobileError::Io {
            detail: error.to_string(),
        })?;
        if !metadata.is_file() {
            return Err(MobileError::InvalidAudio {
                detail: "WAV input must be a regular file".into(),
            });
        }
        Ok(Arc::new(Self {
            audio: soundskip::PcmAudio::read_wav(path)?,
        }))
    }

    /// Marks only after verifying anchor uniqueness over this complete rendition.
    pub fn mark_verified(&self, request: MarkRequest) -> Result<Arc<Annotation>, MobileError> {
        let manifest = soundskip::mark_pcm_v1(
            &self.audio,
            &request.episode_key,
            request.start_ms,
            request.end_ms,
        )?;
        soundskip::resolve(&self.audio, &request.episode_key, &manifest)?;
        Ok(Arc::new(Annotation { manifest }))
    }

    pub fn resolve(
        &self,
        episode_key: String,
        annotation: Arc<Annotation>,
    ) -> Result<ExactResolution, MobileError> {
        Ok(ExactResolution::from_core(
            soundskip::resolve(&self.audio, &episode_key, &annotation.manifest)?,
            Clock::Pcm8Khz,
        ))
    }
}

#[derive(Debug, uniffi::Object)]
pub struct Mp3Audio {
    audio: soundskip::mp3::Mp3Audio,
}

#[uniffi::export]
impl Mp3Audio {
    /// Validates encoded MPEG-1 Layer III frame envelopes, not decoded payloads or CRCs.
    #[uniffi::constructor]
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Arc<Self>, MobileError> {
        Ok(Arc::new(Self {
            audio: soundskip::mp3::Mp3Audio::from_bytes(&bytes)?,
        }))
    }

    #[uniffi::constructor]
    pub fn from_path(path: String) -> Result<Arc<Self>, MobileError> {
        Ok(Arc::new(Self {
            audio: soundskip::mp3::Mp3Audio::read_mp3(path)?,
        }))
    }

    pub fn frame_count(&self) -> u32 {
        self.audio.frame_count() as u32
    }

    pub fn sample_rate(&self) -> u32 {
        self.audio.sample_rate()
    }

    /// Includes the exclusive end boundary; milliseconds are floored, without decoder delay.
    pub fn boundary_ms(&self, frame: u32) -> Result<u32, MobileError> {
        Ok(self.audio.boundary_ms(frame as usize)?)
    }

    /// Request times must name exact encoded frame boundaries; no rounding is performed.
    pub fn mark_verified(&self, request: MarkRequest) -> Result<Arc<Annotation>, MobileError> {
        let manifest = soundskip::mp3::mark(
            &self.audio,
            &request.episode_key,
            request.start_ms,
            request.end_ms,
        )?;
        Ok(Arc::new(Annotation { manifest }))
    }

    pub fn resolve(
        &self,
        episode_key: String,
        annotation: Arc<Annotation>,
    ) -> Result<ExactResolution, MobileError> {
        Ok(ExactResolution::from_core(
            soundskip::mp3::resolve(&self.audio, &episode_key, &annotation.manifest)?,
            Clock::EncodedMp3Frames,
        ))
    }
}
