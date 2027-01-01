use std::{
    ops::ControlFlow,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use soundskip::{acoustic, media, player};

use crate::{Annotation, Clock, ExactResolution, MarkRequest, MobileError};

impl From<player::Error> for MobileError {
    fn from(error: player::Error) -> Self {
        match error {
            player::Error::Exact(error) => error.into(),
            player::Error::Io(error) | player::Error::Media(media::MediaError::Io(error)) => {
                Self::Io {
                    detail: error.to_string(),
                }
            }
            player::Error::Cancelled | player::Error::Media(media::MediaError::Cancelled) => {
                Self::Cancelled
            }
            player::Error::UnverifiedCompletion => Self::UnverifiedCompletion,
            player::Error::Acoustic(error) => acoustic_error(error),
            player::Error::Cache(error) => Self::Io {
                detail: error.to_string(),
            },
            player::Error::Client(error) => Self::InvalidInput {
                detail: error.to_string(),
            },
            player::Error::Media(error) => Self::InvalidAudio {
                detail: error.to_string(),
            },
        }
    }
}

fn acoustic_error(error: acoustic::Error) -> MobileError {
    MobileError::InvalidAcoustic {
        detail: error.to_string(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum InputCompleteness {
    RequireDeclaredDuration,
    CallerVerifiedComplete,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct PlaybackOptions {
    pub block_samples: u32,
    pub max_input_bytes: u64,
    pub max_output_samples: u64,
    pub completeness: InputCompleteness,
}

#[uniffi::export]
pub fn default_playback_options() -> PlaybackOptions {
    let options = player::FileOptions::default();
    PlaybackOptions {
        block_samples: options.decode.block_samples as u32,
        max_input_bytes: options.decode.max_input_bytes,
        max_output_samples: options.decode.max_output_samples,
        completeness: InputCompleteness::RequireDeclaredDuration,
    }
}

impl From<PlaybackOptions> for player::FileOptions {
    fn from(options: PlaybackOptions) -> Self {
        Self {
            decode: media::DecodeOptions {
                block_samples: options.block_samples as usize,
                max_input_bytes: options.max_input_bytes,
                max_output_samples: options.max_output_samples,
                ..Default::default()
            },
            completeness: match options.completeness {
                InputCompleteness::RequireDeclaredDuration => {
                    player::Completeness::RequireDeclaredDuration
                }
                InputCompleteness::CallerVerifiedComplete => {
                    player::Completeness::CallerVerifiedComplete
                }
            },
        }
    }
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum PlaybackProgress {
    Opened {
        sample_rate: u32,
        channels: u32,
    },
    Decoded {
        input_bytes_read: u64,
        decoded_frames: u64,
        output_samples: u64,
    },
    Exact {
        input_bytes: u64,
        audio_units: u64,
        windows_hashed: u64,
    },
}

/// Runs synchronously on the matching thread; false cancels without returning candidates.
#[uniffi::export(callback_interface)]
pub trait PlaybackObserver: Send + Sync {
    fn on_progress(&self, progress: PlaybackProgress) -> bool;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DecodeEnd {
    DeclaredDurationReached,
    CallerVerifiedEof,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct DecodeSummary {
    pub source_sample_rate: u32,
    pub source_channels: u32,
    pub input_bytes_read: u64,
    pub decoded_frames: u64,
    pub output_samples: u64,
    pub end: DecodeEnd,
}

impl From<media::DecodeSummary> for DecodeSummary {
    fn from(summary: media::DecodeSummary) -> Self {
        Self {
            source_sample_rate: summary.source.sample_rate,
            source_channels: summary.source.channels,
            input_bytes_read: summary.progress.input_bytes_read,
            decoded_frames: summary.progress.decoded_frames,
            output_samples: summary.progress.output_samples,
            end: match summary.end {
                media::EndStatus::DeclaredDurationReached => DecodeEnd::DeclaredDurationReached,
                media::EndStatus::UnverifiedEof => DecodeEnd::CallerVerifiedEof,
            },
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FileExactResolution {
    pub exact: ExactResolution,
    pub decode: Option<DecodeSummary>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct AcousticPolicy {
    pub min_similarity: f64,
    pub min_margin: f64,
    pub require_known_inside: bool,
}

#[uniffi::export]
pub fn default_acoustic_policy() -> AcousticPolicy {
    let policy = acoustic::Policy::default();
    AcousticPolicy {
        min_similarity: policy.min_similarity,
        min_margin: policy.min_margin,
        require_known_inside: policy.require_known_inside,
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct AcousticMatchEvidence {
    pub best_similarity: f64,
    pub runner_up_similarity: f64,
    pub unique: bool,
    pub frame: Option<u64>,
}

impl From<acoustic::MatchEvidence> for AcousticMatchEvidence {
    fn from(value: acoustic::MatchEvidence) -> Self {
        Self {
            best_similarity: value.best_similarity,
            runner_up_similarity: value.runner_up_similarity,
            unique: value.unique,
            frame: value.frame,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AcousticGapEvidence {
    KnownMarkedAudio,
    Unknown,
    Removed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AcousticWithheld {
    MissingOrAmbiguousBoundary,
    BoundaryOrder,
    UnknownGap,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct AcousticInterval {
    pub start_sample: u64,
    pub end_sample: u64,
    pub uncertainty_samples: u64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FileAcousticResolution {
    pub clock: Clock,
    pub before: AcousticMatchEvidence,
    pub after: AcousticMatchEvidence,
    pub inside: Option<AcousticMatchEvidence>,
    pub gap: AcousticGapEvidence,
    pub interval: Option<AcousticInterval>,
    pub withheld: Option<AcousticWithheld>,
    pub total_samples: u64,
    pub decode: DecodeSummary,
}

/// A local cancellation scope. Once cancelled, create another session for new work.
#[derive(Debug, uniffi::Object)]
pub struct LocalPlayback {
    options: player::FileOptions,
    cancelled: AtomicBool,
}

#[uniffi::export]
impl LocalPlayback {
    #[uniffi::constructor]
    pub fn new(options: PlaybackOptions) -> Result<Arc<Self>, MobileError> {
        if !(1..=65_536).contains(&options.block_samples)
            || options.max_input_bytes == 0
            || options.max_output_samples == 0
        {
            return Err(MobileError::InvalidInput {
                detail: "invalid playback budgets".into(),
            });
        }
        Ok(Arc::new(Self {
            options: options.into(),
            cancelled: AtomicBool::new(false),
        }))
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.options.decode.cancellation.cancel();
    }

    /// Accepts caller-fetched public v1 JSON; exact errors never trigger an acoustic retry.
    pub fn resolve_file(
        &self,
        path: String,
        episode_key: String,
        annotation_json: String,
        observer: Option<Box<dyn PlaybackObserver>>,
    ) -> Result<FileExactResolution, MobileError> {
        let key = explicit_key(episode_key)?;
        let annotation = Annotation::from_json(annotation_json)?;
        let result = self.run(observer, |context| {
            player::resolve_file(path, &key, &annotation.manifest, &self.options, context)
        })?;
        let clock = match result.clock {
            player::Clock::DecodedPcm8000Hz => Clock::DecodedPcm8Khz,
            player::Clock::EncodedMp3Frames => Clock::EncodedMp3Frames,
        };
        Ok(FileExactResolution {
            exact: ExactResolution::from_core(result.resolution, clock),
            decode: result.decode.map(Into::into),
        })
    }

    /// Returns public v1 JSON only after full-reference exact uniqueness verification.
    pub fn mark_normalized_file(
        &self,
        path: String,
        request: MarkRequest,
        observer: Option<Box<dyn PlaybackObserver>>,
    ) -> Result<String, MobileError> {
        let key = explicit_key(request.episode_key)?;
        let manifest = self.run(observer, |context| {
            let manifest = player::mark_normalized_file(
                &path,
                &key,
                request.start_ms,
                request.end_ms,
                &self.options,
                context,
            )?;
            player::resolve_file(&path, &key, &manifest, &self.options, context)?;
            Ok(manifest)
        })?;
        Annotation { manifest }.to_json()
    }

    /// Local-only document, with sample positions in decoded mono 8000 Hz time.
    pub fn mark_acoustic_file(
        &self,
        path: String,
        start_sample: u64,
        end_sample: u64,
        include_inside: bool,
        observer: Option<Box<dyn PlaybackObserver>>,
    ) -> Result<String, MobileError> {
        self.run(observer, |context| {
            player::mark_acoustic_file(
                path,
                start_sample,
                end_sample,
                include_inside,
                &self.options,
                context,
            )
        })?
        .to_json()
        .map_err(acoustic_error)
    }

    /// Explicit local opt-in; acoustic documents are separate from public v1 annotations.
    pub fn resolve_acoustic_file(
        &self,
        path: String,
        document_json: String,
        policy: AcousticPolicy,
        observer: Option<Box<dyn PlaybackObserver>>,
    ) -> Result<FileAcousticResolution, MobileError> {
        let document =
            acoustic::AnchorDocument::from_json(&document_json).map_err(acoustic_error)?;
        let result = self.run(observer, |context| {
            player::resolve_acoustic_file(
                path,
                document,
                acoustic::Policy {
                    min_similarity: policy.min_similarity,
                    min_margin: policy.min_margin,
                    require_known_inside: policy.require_known_inside,
                },
                &self.options,
                context,
            )
        })?;
        let resolution = result.resolution;
        Ok(FileAcousticResolution {
            clock: Clock::DecodedPcm8Khz,
            before: resolution.before.into(),
            after: resolution.after.into(),
            inside: resolution.inside.map(Into::into),
            gap: match resolution.gap {
                acoustic::GapEvidence::KnownMarkedAudio => AcousticGapEvidence::KnownMarkedAudio,
                acoustic::GapEvidence::Unknown => AcousticGapEvidence::Unknown,
                acoustic::GapEvidence::Removed => AcousticGapEvidence::Removed,
            },
            interval: resolution.interval.map(|value| AcousticInterval {
                start_sample: value.start_sample,
                end_sample: value.end_sample,
                uncertainty_samples: value.uncertainty_samples,
            }),
            withheld: resolution.withheld.map(|value| match value {
                acoustic::Withheld::MissingOrAmbiguousBoundary => {
                    AcousticWithheld::MissingOrAmbiguousBoundary
                }
                acoustic::Withheld::BoundaryOrder => AcousticWithheld::BoundaryOrder,
                acoustic::Withheld::UnknownGap => AcousticWithheld::UnknownGap,
            }),
            total_samples: resolution.total_samples,
            decode: result.decode.into(),
        })
    }
}

fn explicit_key(value: String) -> Result<player::EpisodeKey, MobileError> {
    player::EpisodeKey::new(value).map_err(|error| MobileError::InvalidInput {
        detail: error.to_string(),
    })
}

impl LocalPlayback {
    fn run<T>(
        &self,
        observer: Option<Box<dyn PlaybackObserver>>,
        operation: impl FnOnce(&mut player::Context<'_>) -> Result<T, player::Error>,
    ) -> Result<T, MobileError> {
        let mut progress = |event| {
            let event = match event {
                player::Event::Opened(info) => PlaybackProgress::Opened {
                    sample_rate: info.sample_rate,
                    channels: info.channels,
                },
                player::Event::Decoded(value) => PlaybackProgress::Decoded {
                    input_bytes_read: value.input_bytes_read,
                    decoded_frames: value.decoded_frames,
                    output_samples: value.output_samples,
                },
                player::Event::Exact(value) => PlaybackProgress::Exact {
                    input_bytes: value.input_bytes,
                    audio_units: value.audio_units,
                    windows_hashed: value.windows_hashed,
                },
                // LocalPlayback opts into neither network access nor persistent storage.
                player::Event::Network(_) | player::Event::Cache(_) => {
                    return ControlFlow::Break(());
                }
            };
            if observer
                .as_ref()
                .is_none_or(|observer| observer.on_progress(event))
            {
                ControlFlow::Continue(())
            } else {
                ControlFlow::Break(())
            }
        };
        let result = operation(&mut player::Context {
            cancellation: Some(&self.cancelled),
            progress: Some(&mut progress),
        })?;
        if self.cancelled.load(Ordering::Relaxed) {
            return Err(MobileError::Cancelled);
        }
        Ok(result)
    }
}
