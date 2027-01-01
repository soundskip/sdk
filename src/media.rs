//! Optional local decoding to mono signed i16 at 8 kHz.
//!
//! The clock starts at the first decoded frame. Encoder priming, padding, and
//! container edits are not corrected; these samples are not raw MP3 anchors.
//! Callback output is provisional: discard it on error or cancellation, and
//! inspect [`EndStatus`] before treating end-of-input as a complete recording.

use std::{
    collections::VecDeque,
    f64::consts::PI,
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use symphonia::core::{
    audio::{Channels, SampleBuffer, SignalSpec},
    codecs::DecoderOptions,
    errors::Error as BackendError,
    formats::FormatOptions,
    io::{MediaSource, MediaSourceStream, MediaSourceStreamOptions, ReadOnlySource},
    meta::{Limit, MetadataOptions},
    probe::Hint,
};
use thiserror::Error;

pub const OUTPUT_RATE: u32 = 8_000;
const MAX_PACKET_BYTES: usize = 1_048_576;
const MAX_PACKET_FRAMES: usize = 65_536;
const PHASES: usize = 256;

#[derive(Debug, Error)]
pub enum MediaError {
    #[error("media I/O: {0}")]
    Io(#[from] io::Error),
    #[error("unsupported media: {0}")]
    Unsupported(String),
    #[error("media decode: {0}")]
    Decode(String),
    #[error("truncated media: expected {expected} duration ticks, received {actual}")]
    Truncated { expected: u64, actual: u64 },
    #[error("invalid decode options: {0}")]
    InvalidOptions(&'static str),
    #[error("media decode cancelled")]
    Cancelled,
    #[error("media resource limit: {0}")]
    Limit(&'static str),
    #[error("media contains no decoded audio")]
    Empty,
}

/// Can interrupt processing between reads/packets, but cannot interrupt a blocked reader.
#[derive(Debug, Default, Clone)]
pub struct CancellationToken(Arc<AtomicBool>);

impl CancellationToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

#[derive(Debug, Clone)]
pub struct DecodeOptions {
    /// Maximum samples per callback, in 1..=65536.
    pub block_samples: usize,
    /// Includes probe reads and rereads after seeks; this is not the file size.
    pub max_input_bytes: u64,
    pub max_output_samples: u64,
    pub cancellation: CancellationToken,
}

impl Default for DecodeOptions {
    fn default() -> Self {
        Self {
            block_samples: 800,
            max_input_bytes: 1 << 30,
            max_output_samples: u64::from(OUTPUT_RATE) * 86_400,
            cancellation: CancellationToken::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Continue,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clock {
    /// Zero-based decoder output, including encoder priming and padding.
    DecodedPcm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceInfo {
    pub sample_rate: u32,
    pub channels: u32,
    pub channel_mask: u32,
    pub clock: Clock,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DecodeProgress {
    pub input_bytes_read: u64,
    /// Per-channel frames, before resampling.
    pub decoded_frames: u64,
    /// Samples already delivered to the callback.
    pub output_samples: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct PcmBlock<'a> {
    /// Divide by 8000 for seconds in [`Clock::DecodedPcm`].
    pub start_sample: u64,
    pub samples: &'a [i16],
}

#[derive(Debug, Clone, Copy)]
pub enum DecodeEvent<'a> {
    Opened(SourceInfo),
    Samples(PcmBlock<'a>),
    Progress(DecodeProgress),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndStatus {
    /// Container duration was reached. This is not a checksum or authenticity check.
    DeclaredDurationReached,
    /// The demuxer cannot distinguish a clean EOF from a missing final packet.
    UnverifiedEof,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeSummary {
    pub source: SourceInfo,
    pub progress: DecodeProgress,
    pub end: EndStatus,
}

/// Decodes a local file from its beginning. No external process or network is used.
pub fn decode_file(
    path: impl AsRef<Path>,
    options: &DecodeOptions,
    callback: impl FnMut(DecodeEvent<'_>) -> Control,
) -> Result<DecodeSummary, MediaError> {
    let path = path.as_ref();
    if !std::fs::metadata(path)?.is_file() {
        return Err(MediaError::Unsupported(
            "path must be a regular file".into(),
        ));
    }
    let file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(MediaError::Unsupported(
            "path must be a regular file".into(),
        ));
    }
    decode_source(
        Box::new(file),
        path.extension().and_then(|s| s.to_str()),
        options,
        callback,
    )
}

/// Reads progressively without buffering the whole input or pretending it is seekable.
/// ADTS, MP3, and ordinary WAV work; M4A requires streamable container ordering.
pub fn decode_reader<R: Read + Send + Sync + 'static>(
    reader: R,
    extension_hint: Option<&str>,
    options: &DecodeOptions,
    callback: impl FnMut(DecodeEvent<'_>) -> Control,
) -> Result<DecodeSummary, MediaError> {
    decode_source(
        Box::new(ReadOnlySource::new(reader)),
        extension_hint,
        options,
        callback,
    )
}

/// Uses the caller's seekable input, initially positioned at its beginning.
/// `byte_len` is the total source length, or None if unknown.
pub fn decode_seekable<R: Read + Seek + Send + Sync + 'static>(
    reader: R,
    byte_len: Option<u64>,
    extension_hint: Option<&str>,
    options: &DecodeOptions,
    callback: impl FnMut(DecodeEvent<'_>) -> Control,
) -> Result<DecodeSummary, MediaError> {
    decode_source(
        Box::new(SeekableSource { reader, byte_len }),
        extension_hint,
        options,
        callback,
    )
}

struct SeekableSource<R> {
    reader: R,
    byte_len: Option<u64>,
}

impl<R: Read> Read for SeekableSource<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reader.read(buf)
    }
}

impl<R: Seek> Seek for SeekableSource<R> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.reader.seek(pos)
    }
}

impl<R: Read + Seek + Send + Sync> MediaSource for SeekableSource<R> {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        self.byte_len
    }
}

#[derive(Clone)]
struct ReadState {
    bytes: Arc<AtomicU64>,
    exceeded: Arc<AtomicBool>,
    cancellation: CancellationToken,
}

impl ReadState {
    fn check(&self) -> Result<(), MediaError> {
        if self.cancellation.is_cancelled() {
            Err(MediaError::Cancelled)
        } else if self.exceeded.load(Ordering::Relaxed) {
            Err(MediaError::Limit("encoded input bytes"))
        } else {
            Ok(())
        }
    }

    fn backend_error(&self, error: BackendError) -> MediaError {
        if let Err(error) = self.check() {
            return error;
        }
        match error {
            BackendError::Unsupported(message) => MediaError::Unsupported(message.into()),
            BackendError::IoError(error) => MediaError::Io(error),
            other => MediaError::Decode(other.to_string()),
        }
    }
}

struct BudgetSource {
    inner: Box<dyn MediaSource>,
    state: ReadState,
    max_bytes: u64,
}

impl Read for BudgetSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.state.check().map_err(io::Error::other)?;
        if buf.is_empty() {
            return Ok(0);
        }
        let remaining = self.max_bytes - self.state.bytes.load(Ordering::Relaxed);
        if remaining == 0 {
            let mut probe = [0];
            if self.inner.read(&mut probe)? == 0 {
                return Ok(0);
            }
            self.state.exceeded.store(true, Ordering::Relaxed);
            return Err(io::Error::other("encoded input byte limit"));
        }
        let len = buf.len().min(remaining.min(usize::MAX as u64) as usize);
        let n = self.inner.read(&mut buf[..len])?;
        self.state.bytes.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

impl Seek for BudgetSource {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.state.check().map_err(io::Error::other)?;
        self.inner.seek(pos)
    }
}

impl MediaSource for BudgetSource {
    fn is_seekable(&self) -> bool {
        self.inner.is_seekable()
    }

    fn byte_len(&self) -> Option<u64> {
        self.inner.byte_len()
    }
}

fn notify(
    callback: &mut impl FnMut(DecodeEvent<'_>) -> Control,
    event: DecodeEvent<'_>,
    state: &ReadState,
) -> Result<(), MediaError> {
    state.check()?;
    if callback(event) == Control::Cancel {
        return Err(MediaError::Cancelled);
    }
    state.check()
}

fn decode_source(
    source: Box<dyn MediaSource>,
    extension_hint: Option<&str>,
    options: &DecodeOptions,
    mut callback: impl FnMut(DecodeEvent<'_>) -> Control,
) -> Result<DecodeSummary, MediaError> {
    if !(1..=65_536).contains(&options.block_samples) {
        return Err(MediaError::InvalidOptions(
            "block_samples must be in 1..=65536",
        ));
    }
    if options.max_input_bytes == 0 || options.max_output_samples == 0 {
        return Err(MediaError::InvalidOptions(
            "resource limits must be positive",
        ));
    }
    let state = ReadState {
        bytes: Arc::new(AtomicU64::new(0)),
        exceeded: Arc::new(AtomicBool::new(false)),
        cancellation: options.cancellation.clone(),
    };
    notify(
        &mut callback,
        DecodeEvent::Progress(DecodeProgress::default()),
        &state,
    )?;
    let stream = MediaSourceStream::new(
        Box::new(BudgetSource {
            inner: source,
            state: state.clone(),
            max_bytes: options.max_input_bytes,
        }),
        MediaSourceStreamOptions { buffer_len: 65_536 },
    );
    let mut hint = Hint::new();
    if let Some(extension) = extension_hint {
        hint.with_extension(extension);
    }
    // A raw decoded clock avoids silently mixing container edits with MP3-frame clocks.
    let format_options = FormatOptions {
        enable_gapless: false,
        ..Default::default()
    };
    let metadata_options = MetadataOptions {
        limit_metadata_bytes: Limit::Maximum(65_536),
        limit_visual_bytes: Limit::Maximum(0),
    };
    let mut format = symphonia::default::get_probe()
        .format(&hint, stream, &format_options, &metadata_options)
        .map_err(|error| state.backend_error(error))?
        .format;
    if format.tracks().len() != 1 {
        return Err(MediaError::Unsupported(
            "exactly one audio track is required".into(),
        ));
    }
    let track = format.default_track().ok_or(MediaError::Empty)?;
    let track_id = track.id;
    let params = track.codec_params.clone();
    if let Some(time_base) = params.time_base
        && (time_base.numer == 0 || time_base.denom == 0)
    {
        return Err(MediaError::Unsupported("invalid time base".into()));
    }
    if params
        .sample_rate
        .is_some_and(|rate| !(1_000..=192_000).contains(&rate))
        || params
            .channels
            .is_some_and(|channels| !(1..=8).contains(&channels.count()))
    {
        return Err(MediaError::Unsupported(
            "expected 1..=8 channels at 1000..=192000 Hz".into(),
        ));
    }
    if params
        .max_frames_per_packet
        .is_some_and(|frames| frames > MAX_PACKET_FRAMES as u64)
    {
        return Err(MediaError::Limit("declared packet exceeds 65536 frames"));
    }
    let mut decoder = symphonia::default::get_codecs()
        .make(&params, &DecoderOptions::default())
        .map_err(|error| state.backend_error(error))?;
    // ADTS and headerless MP3 durations can be bitrate estimates, not truncation checks.
    let declared_duration = if params.codec == symphonia::core::codecs::CODEC_TYPE_AAC {
        params.extra_data.as_ref().and(params.n_frames)
    } else if params.codec == symphonia::core::codecs::CODEC_TYPE_MP3 {
        params.delay.and(params.n_frames)
    } else {
        params.n_frames
    }
    .filter(|duration| *duration != 0);
    let mut output = Output::new(&mut callback, options, &state);
    let mut normalizer: Option<Normalizer> = None;
    let mut converted = None;
    let mut decoded_frames = 0_u64;
    let mut packet_end = 0_u64;
    loop {
        state.check()?;
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            Err(BackendError::IoError(error)) if error.kind() == io::ErrorKind::UnexpectedEof => {
                state.check()?;
                break;
            }
            Err(error) => return Err(state.backend_error(error)),
        };
        if packet.track_id() != track_id {
            return Err(MediaError::Unsupported(
                "track changed during decode".into(),
            ));
        }
        if packet.data.len() > MAX_PACKET_BYTES {
            return Err(MediaError::Limit("encoded packet exceeds 1 MiB"));
        }
        if packet.ts != packet_end {
            return Err(MediaError::Unsupported(
                "non-contiguous packet timestamps".into(),
            ));
        }
        packet_end = packet
            .ts
            .checked_add(packet.dur)
            .ok_or(MediaError::Limit("timestamp overflow"))?;
        let decoded = decoder
            .decode(&packet)
            .map_err(|error| state.backend_error(error))?;
        let spec = *decoded.spec();
        let channels = spec.channels.count();
        if !(1_000..=192_000).contains(&spec.rate) || !(1..=8).contains(&channels) {
            return Err(MediaError::Unsupported(
                "expected 1..=8 channels at 1000..=192000 Hz".into(),
            ));
        }
        if decoded.capacity() > MAX_PACKET_FRAMES || decoded.frames() > MAX_PACKET_FRAMES {
            return Err(MediaError::Limit("decoded packet exceeds 65536 frames"));
        }
        let normalizer = match normalizer.as_mut() {
            Some(normalizer) => {
                if normalizer.spec != spec {
                    return Err(MediaError::Unsupported(
                        "audio format changes midstream".into(),
                    ));
                }
                normalizer
            }
            None => {
                let new = Normalizer::new(spec)?;
                notify(output.callback, DecodeEvent::Opened(new.info()), &state)?;
                normalizer.insert(new)
            }
        };
        let buffer = converted
            .get_or_insert_with(|| SampleBuffer::<f32>::new(MAX_PACKET_FRAMES as u64, spec));
        buffer.copy_interleaved_ref(decoded);
        for frame in buffer.samples().chunks_exact(channels) {
            normalizer.push(frame, &mut output)?;
            decoded_frames += 1;
        }
        output.progress(decoded_frames)?;
        while !format.metadata().is_latest() {
            format.metadata().pop();
        }
    }
    if let Some(expected) = declared_duration
        && packet_end < expected
    {
        return Err(MediaError::Truncated {
            expected,
            actual: packet_end,
        });
    }
    let mut normalizer = normalizer.ok_or(MediaError::Empty)?;
    if let (Some(expected), Some(time_base)) = (declared_duration, params.time_base) {
        let actual = u128::from(decoded_frames) * u128::from(time_base.denom)
            / (u128::from(normalizer.spec.rate) * u128::from(time_base.numer));
        // WAV demuxers can advertise a full packet after returning only its surviving bytes.
        if actual < u128::from(expected) {
            return Err(MediaError::Truncated {
                expected,
                actual: actual as u64,
            });
        }
    }
    if decoded_frames == 0 {
        return Err(MediaError::Empty);
    }
    if decoder.finalize().verify_ok == Some(false) {
        return Err(MediaError::Decode("decoder integrity check failed".into()));
    }
    normalizer.finish(&mut output)?;
    output.flush()?;
    let progress = output.progress(decoded_frames)?;
    Ok(DecodeSummary {
        source: normalizer.info(),
        progress,
        end: if declared_duration.is_some() {
            EndStatus::DeclaredDurationReached
        } else {
            EndStatus::UnverifiedEof
        },
    })
}

struct Output<'a, F> {
    callback: &'a mut F,
    block: Vec<i16>,
    block_samples: usize,
    delivered: u64,
    max_samples: u64,
    state: &'a ReadState,
}

impl<'a, F: FnMut(DecodeEvent<'_>) -> Control> Output<'a, F> {
    fn new(callback: &'a mut F, options: &DecodeOptions, state: &'a ReadState) -> Self {
        Self {
            callback,
            block: Vec::with_capacity(options.block_samples),
            block_samples: options.block_samples,
            delivered: 0,
            max_samples: options.max_output_samples,
            state,
        }
    }

    fn push(&mut self, sample: f64) -> Result<(), MediaError> {
        if self.delivered + self.block.len() as u64 >= self.max_samples {
            return Err(MediaError::Limit("normalized output samples"));
        }
        self.block
            .push((sample * 32768.0).round().clamp(-32768.0, 32767.0) as i16);
        if self.block.len() == self.block_samples {
            self.flush()?;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), MediaError> {
        if !self.block.is_empty() {
            notify(
                self.callback,
                DecodeEvent::Samples(PcmBlock {
                    start_sample: self.delivered,
                    samples: &self.block,
                }),
                self.state,
            )?;
            self.delivered += self.block.len() as u64;
            self.block.clear();
        }
        Ok(())
    }

    fn progress(&mut self, decoded_frames: u64) -> Result<DecodeProgress, MediaError> {
        let progress = DecodeProgress {
            input_bytes_read: self.state.bytes.load(Ordering::Relaxed),
            decoded_frames,
            output_samples: self.delivered,
        };
        notify(self.callback, DecodeEvent::Progress(progress), self.state)?;
        Ok(progress)
    }
}

struct Normalizer {
    spec: SignalSpec,
    weights: Vec<f64>,
    resampler: Option<Resampler>,
}

impl Normalizer {
    fn new(spec: SignalSpec) -> Result<Self, MediaError> {
        let mut weights: Vec<f64> = spec
            .channels
            .iter()
            .map(|channel| {
                if channel.intersects(Channels::LFE1 | Channels::LFE2) {
                    0.0
                } else {
                    1.0
                }
            })
            .collect();
        let sum: f64 = weights.iter().sum();
        if sum == 0.0 {
            return Err(MediaError::Unsupported(
                "channel layout contains only LFE".into(),
            ));
        }
        for weight in &mut weights {
            *weight /= sum;
        }
        Ok(Self {
            spec,
            weights,
            resampler: (spec.rate != OUTPUT_RATE).then(|| Resampler::new(spec.rate)),
        })
    }

    fn info(&self) -> SourceInfo {
        SourceInfo {
            sample_rate: self.spec.rate,
            channels: self.spec.channels.count() as u32,
            channel_mask: self.spec.channels.bits(),
            clock: Clock::DecodedPcm,
        }
    }

    fn push(
        &mut self,
        frame: &[f32],
        output: &mut Output<'_, impl FnMut(DecodeEvent<'_>) -> Control>,
    ) -> Result<(), MediaError> {
        let mut mono = 0.0;
        for (&sample, weight) in frame.iter().zip(&self.weights) {
            if !sample.is_finite() {
                return Err(MediaError::Decode("non-finite PCM sample".into()));
            }
            mono += f64::from(sample).clamp(-1.0, 1.0) * weight;
        }
        if let Some(resampler) = &mut self.resampler {
            resampler.push(mono, output)
        } else {
            output.push(mono)
        }
    }

    fn finish(
        &mut self,
        output: &mut Output<'_, impl FnMut(DecodeEvent<'_>) -> Control>,
    ) -> Result<(), MediaError> {
        if let Some(resampler) = &mut self.resampler {
            resampler.emit(true, output)?;
        }
        Ok(())
    }
}

struct Resampler {
    rate: u32,
    radius: usize,
    kernels: Vec<Vec<f64>>,
    samples: VecDeque<f64>,
    base: u64,
    received: u64,
    next: u64,
}

impl Resampler {
    fn new(rate: u32) -> Self {
        let cutoff = 0.9 * (f64::from(OUTPUT_RATE) / f64::from(rate)).min(1.0);
        let radius = (24.0 / cutoff).ceil() as usize;
        let kernels = (0..PHASES)
            .map(|phase| {
                let fraction = phase as f64 / PHASES as f64;
                let mut kernel: Vec<f64> = (-(radius as i32)..=radius as i32)
                    .map(|tap| {
                        let distance = f64::from(tap) - fraction;
                        let x = PI * cutoff * distance;
                        let sinc = if x.abs() < 1e-12 { 1.0 } else { x.sin() / x };
                        let window = if distance.abs() <= radius as f64 {
                            let position = PI * distance / radius as f64;
                            0.42 + 0.5 * position.cos() + 0.08 * (2.0 * position).cos()
                        } else {
                            0.0
                        };
                        cutoff * sinc * window
                    })
                    .collect();
                let sum: f64 = kernel.iter().sum();
                for value in &mut kernel {
                    *value /= sum;
                }
                kernel
            })
            .collect();
        Self {
            rate,
            radius,
            kernels,
            samples: VecDeque::new(),
            base: 0,
            received: 0,
            next: 0,
        }
    }

    fn push(
        &mut self,
        sample: f64,
        output: &mut Output<'_, impl FnMut(DecodeEvent<'_>) -> Control>,
    ) -> Result<(), MediaError> {
        self.samples.push_back(sample);
        self.received += 1;
        self.emit(false, output)
    }

    fn emit(
        &mut self,
        finish: bool,
        output: &mut Output<'_, impl FnMut(DecodeEvent<'_>) -> Control>,
    ) -> Result<(), MediaError> {
        // Integer positions prevent packet boundaries or long recordings from shifting the clock.
        while u128::from(self.next) * u128::from(self.rate)
            < u128::from(self.received) * u128::from(OUTPUT_RATE)
        {
            let position = u128::from(self.next) * u128::from(self.rate);
            let centre = (position / u128::from(OUTPUT_RATE)) as u64;
            if !finish && centre + self.radius as u64 >= self.received {
                break;
            }
            let phase =
                (position % u128::from(OUTPUT_RATE)) as usize * PHASES / OUTPUT_RATE as usize;
            let mut value = 0.0;
            for (index, coefficient) in self.kernels[phase].iter().enumerate() {
                let source_index = i128::from(centre) + index as i128 - self.radius as i128;
                if source_index >= i128::from(self.base) && source_index < i128::from(self.received)
                {
                    value += self.samples[(source_index as u64 - self.base) as usize] * coefficient;
                }
            }
            output.push(value)?;
            self.next += 1;
            let next_centre =
                (u128::from(self.next) * u128::from(self.rate) / u128::from(OUTPUT_RATE)) as u64;
            let retain_from = next_centre.saturating_sub(self.radius as u64);
            while self.base < retain_from && !self.samples.is_empty() {
                self.samples.pop_front();
                self.base += 1;
            }
        }
        Ok(())
    }
}
