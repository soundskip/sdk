//! File-based playback proposals. Matching never authorizes a skip or a contribution.
#![doc = include_str!("../docs/player.md")]

use std::{
    fs::File,
    io::Read,
    ops::ControlFlow,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use thiserror::Error;

use crate::{Manifest, Resolution, Segment, acoustic, client, media, stream};
pub use client::{EpisodeKey, Identification, PodcastKind, identify};

mod cached;
pub use cached::{AcousticCache, CacheEvent, CachedAcousticResult};

#[derive(Debug, Error)]
pub enum Error {
    #[error(transparent)]
    Client(#[from] client::Error),
    #[error(transparent)]
    Exact(#[from] crate::Error),
    #[error(transparent)]
    Acoustic(#[from] acoustic::Error),
    #[error(transparent)]
    Media(#[from] media::MediaError),
    #[error(transparent)]
    Cache(#[from] crate::cache::Error),
    #[error("local file: {0}")]
    Io(#[from] std::io::Error),
    #[error("playback workflow cancelled")]
    Cancelled,
    #[error(
        "input completeness is unverified; independently verify the recording before opting in"
    )]
    UnverifiedCompletion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clock {
    /// Zero-based normalized samples / 8000, including codec priming and padding.
    DecodedPcm8000Hz,
    /// Encoded MPEG frames, independent of the player's decoded playback clock.
    EncodedMp3Frames,
}

#[derive(Debug)]
pub struct ExactResult {
    pub resolution: Resolution,
    pub clock: Clock,
    pub decode: Option<media::DecodeSummary>,
}

#[derive(Debug)]
pub struct AcousticResult {
    pub resolution: acoustic::Resolution,
    pub decode: media::DecodeSummary,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Completeness {
    /// Reject unknown-duration EOF. A declared duration is not authentication.
    #[default]
    RequireDeclaredDuration,
    /// The caller independently verified that the input is the complete intended recording.
    CallerVerifiedComplete,
}

#[derive(Debug, Default, Clone)]
pub struct FileOptions {
    pub decode: media::DecodeOptions,
    pub completeness: Completeness,
}

#[derive(Debug, Clone, Copy)]
pub enum Event {
    Network(client::Progress),
    Opened(media::SourceInfo),
    Decoded(media::DecodeProgress),
    Exact(stream::Progress),
    Cache(CacheEvent),
}

/// Callbacks contain progress only; cancellation cannot interrupt a blocked read.
#[derive(Default)]
pub struct Context<'a> {
    pub cancellation: Option<&'a AtomicBool>,
    pub progress: Option<&'a mut dyn FnMut(Event) -> ControlFlow<()>>,
}

impl Context<'_> {
    fn check(&self) -> Result<(), Error> {
        if self
            .cancellation
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
        {
            return Err(Error::Cancelled);
        }
        Ok(())
    }

    fn emit(&mut self, event: Event) -> Result<(), Error> {
        self.check()?;
        if self
            .progress
            .as_mut()
            .is_some_and(|callback| callback(event).is_break())
        {
            return Err(Error::Cancelled);
        }
        self.check()
    }
}

pub struct Api<T> {
    client: client::Client<T>,
}

impl<T: client::Transport> Api<T> {
    pub fn new(client: client::Client<T>) -> Self {
        Self { client }
    }

    /// Explicit writes and cache policy remain on the underlying metadata client.
    pub fn client_mut(&mut self) -> &mut client::Client<T> {
        &mut self.client
    }

    pub fn lookup(
        &mut self,
        key: &EpisodeKey,
        context: &mut Context<'_>,
    ) -> Result<client::Lookup, Error> {
        context.check()?;
        let cancellation = context.cancellation;
        let mut callback = |event| match context.emit(Event::Network(event)) {
            Ok(()) => ControlFlow::Continue(()),
            Err(_) => ControlFlow::Break(()),
        };
        let result = self.client.lookup_with(
            key,
            client::CacheMode::Fresh,
            &mut client::RequestContext {
                cancellation,
                progress: Some(&mut callback),
            },
        )?;
        context.check()?;
        Ok(result)
    }

    /// A fresh 404 returns None. Local errors are final, with no weaker retry.
    pub fn find_segments(
        &mut self,
        path: impl AsRef<Path>,
        key: &EpisodeKey,
        options: &FileOptions,
        context: &mut Context<'_>,
    ) -> Result<Option<ExactResult>, Error> {
        match self.lookup(key, context)? {
            client::Lookup::NotFound => Ok(None),
            client::Lookup::Found(manifest) => {
                resolve_file(path, key, &manifest, options, context).map(Some)
            }
        }
    }
}

fn decode_into(
    path: impl AsRef<Path>,
    options: &FileOptions,
    context: &mut Context<'_>,
    consume: impl FnMut(media::PcmBlock<'_>) -> Result<(), Error>,
) -> Result<media::DecodeSummary, Error> {
    decode_with(options, context, consume, |callback| {
        media::decode_file(path, &options.decode, callback)
    })
}

fn decode_with(
    options: &FileOptions,
    context: &mut Context<'_>,
    mut consume: impl FnMut(media::PcmBlock<'_>) -> Result<(), Error>,
    decode: impl FnOnce(
        &mut dyn FnMut(media::DecodeEvent<'_>) -> media::Control,
    ) -> Result<media::DecodeSummary, media::MediaError>,
) -> Result<media::DecodeSummary, Error> {
    context.check()?;
    let mut failure = None;
    let decoded = decode(&mut |event| {
        let result = context.check().and_then(|()| match event {
            media::DecodeEvent::Samples(block) => consume(block),
            media::DecodeEvent::Opened(source) => context.emit(Event::Opened(source)),
            media::DecodeEvent::Progress(progress) => context.emit(Event::Decoded(progress)),
        });
        match result {
            Ok(()) => media::Control::Continue,
            Err(error) => {
                failure = Some(error);
                media::Control::Cancel
            }
        }
    });
    if let Some(error) = failure {
        return Err(error);
    }
    let summary = decoded?;
    context.check()?;
    if options.decode.cancellation.is_cancelled() {
        return Err(Error::Cancelled);
    }
    if summary.end == media::EndStatus::UnverifiedEof
        && options.completeness != Completeness::CallerVerifiedComplete
    {
        return Err(Error::UnverifiedCompletion);
    }
    Ok(summary)
}

/// Generic public v1 PCM anchors require identical normalized samples, not merely similar audio.
/// No interval is returned until the whole recording has been scanned successfully.
pub fn resolve_file(
    path: impl AsRef<Path>,
    key: &EpisodeKey,
    manifest: &Manifest,
    options: &FileOptions,
    context: &mut Context<'_>,
) -> Result<ExactResult, Error> {
    manifest.validate()?;
    if manifest.version != 1 || manifest.episode_key != key.as_str() {
        return Err(crate::Error::EpisodeMismatch.into());
    }
    if manifest
        .segments
        .first()
        .is_some_and(|s| s.algorithm == crate::MP3_ALGORITHM)
    {
        return resolve_mp3(path.as_ref(), key, manifest, options, context);
    }
    let mut resolver = stream::PcmStreamResolver::new(key.as_str(), manifest)?;
    let summary = decode_into(path, options, context, |block| {
        resolver.push(block.samples)?;
        Ok(())
    })?;
    context.emit(Event::Exact(resolver.progress()))?;
    if options.decode.cancellation.is_cancelled() {
        return Err(Error::Cancelled);
    }
    Ok(ExactResult {
        resolution: resolver.finish(stream::StreamEnd::Complete)?,
        clock: Clock::DecodedPcm8000Hz,
        decode: Some(summary),
    })
}

fn resolve_mp3(
    path: &Path,
    key: &EpisodeKey,
    manifest: &Manifest,
    options: &FileOptions,
    context: &mut Context<'_>,
) -> Result<ExactResult, Error> {
    context.check()?;
    if options.completeness != Completeness::CallerVerifiedComplete {
        return Err(Error::UnverifiedCompletion);
    }
    if !std::fs::metadata(path)?.is_file() {
        return Err(media::MediaError::Unsupported("expected a regular file".into()).into());
    }
    let mut file = File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > options.decode.max_input_bytes {
        return Err(
            media::MediaError::Limit("expected a regular file within the input budget").into(),
        );
    }
    let mut resolver = stream::Mp3StreamResolver::new(key.as_str(), manifest)?
        .with_expected_input_bytes(metadata.len())?;
    let mut bytes = [0; 32768];
    loop {
        context.check()?;
        if options.decode.cancellation.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let count = file.read(&mut bytes)?;
        if count == 0 {
            break;
        }
        let progress = resolver.push(&bytes[..count])?;
        context.emit(Event::Exact(progress))?;
    }
    context.check()?;
    let progress = resolver.progress();
    if progress.input_bytes != metadata.len() || file.metadata()?.len() != metadata.len() {
        return Err(media::MediaError::Decode("file size changed while reading".into()).into());
    }
    Ok(ExactResult {
        resolution: resolver.finish(stream::StreamEnd::Complete)?,
        clock: Clock::EncodedMp3Frames,
        decode: None,
    })
}

/// Marks a 10 ms-aligned interval in decoded PCM time, retaining only two one-second anchors.
/// This produces a public v1 document; re-encoding generally requires the local acoustic API instead.
pub fn mark_normalized_file(
    path: impl AsRef<Path>,
    key: &EpisodeKey,
    start_ms: u32,
    end_ms: u32,
    options: &FileOptions,
    context: &mut Context<'_>,
) -> Result<Manifest, Error> {
    crate::validate_times(start_ms, end_ms)?;
    let ranges = [
        (u64::from(start_ms) * 8 - 8000, u64::from(start_ms) * 8),
        (u64::from(end_ms) * 8, u64::from(end_ms) * 8 + 8000),
    ];
    let mut anchors = [Vec::with_capacity(16000), Vec::with_capacity(16000)];
    decode_into(path, options, context, |block| {
        let block_end = block.start_sample + block.samples.len() as u64;
        for ((start, end), bytes) in ranges.iter().zip(&mut anchors) {
            let lo = (*start).max(block.start_sample);
            let hi = (*end).min(block_end);
            if lo < hi {
                for sample in &block.samples
                    [(lo - block.start_sample) as usize..(hi - block.start_sample) as usize]
                {
                    bytes.extend_from_slice(&sample.to_le_bytes());
                }
            }
        }
        Ok(())
    })?;
    if anchors.iter().any(|bytes| bytes.len() != 16000) {
        return Err(
            crate::Error::InvalidAudio("mark requires one second before and after".into()).into(),
        );
    }
    let manifest = Manifest {
        version: 1,
        episode_key: key.to_string(),
        segments: vec![Segment {
            category: "sponsor".into(),
            start_ms,
            end_ms,
            algorithm: crate::ALGORITHM.into(),
            before: crate::digest_hex(&anchors[0]),
            after: crate::digest_hex(&anchors[1]),
        }],
    };
    manifest.validate()?;
    Ok(manifest)
}

/// Captures bounded local spectral anchors in the decoded 8 kHz sample clock.
pub fn mark_acoustic_file(
    path: impl AsRef<Path>,
    start_sample: u64,
    end_sample: u64,
    include_inside: bool,
    options: &FileOptions,
    context: &mut Context<'_>,
) -> Result<acoustic::AnchorDocument, Error> {
    let mut marker = acoustic::Marker::new(start_sample, end_sample, include_inside)?;
    fingerprint_into(
        options,
        context,
        |chunk| Ok(marker.push(chunk)?),
        |callback| media::decode_file(path, &options.decode, callback),
    )?;
    Ok(marker.finish()?)
}

/// Explicit local acoustic matching; Policy::default() withholds unknown inside content.
pub fn resolve_acoustic_file(
    path: impl AsRef<Path>,
    document: acoustic::AnchorDocument,
    policy: acoustic::Policy,
    options: &FileOptions,
    context: &mut Context<'_>,
) -> Result<AcousticResult, Error> {
    let mut scanner = acoustic::Scanner::new(document, policy)?;
    let summary = fingerprint_into(
        options,
        context,
        |chunk| Ok(scanner.push(chunk)?),
        |callback| media::decode_file(path, &options.decode, callback),
    )?;
    Ok(AcousticResult {
        resolution: scanner.finish()?,
        decode: summary,
    })
}

fn fingerprint_into(
    options: &FileOptions,
    context: &mut Context<'_>,
    mut consume: impl FnMut(&acoustic::FingerprintChunk) -> Result<(), Error>,
    decode: impl FnOnce(
        &mut dyn FnMut(media::DecodeEvent<'_>) -> media::Control,
    ) -> Result<media::DecodeSummary, media::MediaError>,
) -> Result<media::DecodeSummary, Error> {
    let mut fingerprinter = acoustic::Fingerprinter::new();
    let summary = decode_with(
        options,
        context,
        |block| consume(&fingerprinter.push(block.samples)?),
        decode,
    )?;
    consume(&fingerprinter.finish())?;
    Ok(summary)
}
