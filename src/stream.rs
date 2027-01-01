//! Bounded exact matching. Only a completed whole-input scan can establish uniqueness.
//!
//! `push` never exposes intervals. Call `finish(StreamEnd::Complete)` only after the
//! transport/container verifies EOF; a missing suffix at a legal frame or sample boundary
//! cannot be detected from audio alone. Raw MP3 uses encoded frame time, PCM decoded time.

use std::{collections::HashMap, collections::VecDeque, ops::ControlFlow};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    ALGORITHM, ANCHOR_BYTES, Error, GRID_BYTES, LocalSegment, MAX_TIME_MS, MP3_ALGORITHM, Manifest,
    Match, Resolution, mp3,
};

const PCM_SAMPLES: usize = ANCHOR_BYTES / 2;
const PCM_STRIDE: usize = GRID_BYTES / 2;
const MAX_PCM_SAMPLES: u64 = MAX_TIME_MS as u64 * 8;
const MAX_FRAME_BYTES: usize = 1441;
const FRAME_SAMPLES: u64 = 1152;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExactClock {
    Pcm8kSamples,
    Mp3Frames,
}

/// Offsets name window starts in `clock` units. Records are provisional until finish.
/// Cache writers must bind records to a complete local input identity and algorithm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fingerprint {
    pub clock: ExactClock,
    pub offset: u64,
    pub digest: [u8; 32],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub clock: ExactClock,
    pub input_bytes: u64,
    pub audio_units: u64,
    pub windows_hashed: u64,
    /// Retained audio payload only, excluding manifest/matches and caller-owned input.
    pub buffered_audio_bytes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamEvent {
    Fingerprint(Fingerprint),
    Progress(Progress),
}

/// The caller, not the matcher, must verify transport/container completeness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamEnd {
    Complete,
    Incomplete,
}

type Observer<'a> = Option<&'a mut dyn FnMut(StreamEvent) -> ControlFlow<()>>;

fn emit(observer: &mut Observer<'_>, event: StreamEvent) -> Result<(), Error> {
    if let Some(callback) = observer
        && callback(event).is_break()
    {
        return Err(bad("stream cancelled"));
    }
    Ok(())
}

fn bad(message: &str) -> Error {
    Error::InvalidAudio(message.into())
}

struct Matcher {
    manifest: Manifest,
    matches: HashMap<[u8; 32], Match>,
    poisoned: bool,
    windows: u64,
    expected_input_bytes: Option<u64>,
}

impl Matcher {
    fn new(key: &str, manifest: &Manifest, mp3: bool) -> Result<Self, Error> {
        manifest.validate()?;
        crate::validate_versioned_key(if mp3 { 1 } else { manifest.version }, key)?;
        let algorithm = if mp3 { MP3_ALGORITHM } else { ALGORITHM };
        if (mp3 && manifest.version != 1)
            || manifest.segments.iter().any(|s| s.algorithm != algorithm)
        {
            return Err(crate::invalid(if mp3 {
                "MP3 resolver requires version 1 MP3 anchors"
            } else {
                "PCM resolver requires PCM anchors"
            }));
        }
        if key != manifest.episode_key {
            return Err(Error::EpisodeMismatch);
        }
        let mut matches = HashMap::new();
        for segment in &manifest.segments {
            matches
                .entry(crate::decode_digest(&segment.before)?)
                .or_default();
            matches
                .entry(crate::decode_digest(&segment.after)?)
                .or_default();
        }
        Ok(Self {
            manifest: manifest.clone(),
            matches,
            poisoned: false,
            windows: 0,
            expected_input_bytes: None,
        })
    }

    fn begin_push(&mut self) -> Result<(), Error> {
        if self.poisoned {
            return Err(bad("stream previously failed or was cancelled"));
        }
        // Every early return, including observer cancellation, must poison finish.
        self.poisoned = true;
        Ok(())
    }

    fn record(
        &mut self,
        clock: ExactClock,
        offset: usize,
        digest: [u8; 32],
        observer: &mut Observer<'_>,
    ) -> Result<(), Error> {
        self.windows += 1;
        if let Some(found) = self.matches.get_mut(&digest) {
            *found = match found {
                Match::Missing => Match::Unique(offset),
                _ => Match::Ambiguous,
            };
        }
        emit(
            observer,
            StreamEvent::Fingerprint(Fingerprint {
                clock,
                offset: offset as u64,
                digest,
            }),
        )
    }

    fn expect_input_bytes(&mut self, bytes: u64, received: u64, max: u64) -> Result<(), Error> {
        if self.poisoned || bytes < received || bytes > max {
            return Err(bad("invalid expected input length or failed stream"));
        }
        self.expected_input_bytes = Some(bytes);
        Ok(())
    }

    fn check_input_bytes(&self, bytes: u64) -> Result<(), Error> {
        if self
            .expected_input_bytes
            .is_some_and(|expected| bytes > expected)
        {
            return Err(bad("input exceeds expected length"));
        }
        Ok(())
    }

    fn check_end(&self, end: StreamEnd, input_bytes: u64) -> Result<(), Error> {
        if self.poisoned {
            return Err(bad("stream previously failed or was cancelled"));
        }
        if end != StreamEnd::Complete {
            return Err(bad("incomplete stream"));
        }
        if self
            .expected_input_bytes
            .is_some_and(|expected| input_bytes != expected)
        {
            return Err(bad("input length does not match expected length"));
        }
        Ok(())
    }

    fn resolve(&self, anchor_units: usize, rate: u32, mp3: bool) -> Result<Resolution, Error> {
        let mut intervals = Vec::new();
        for (index, segment) in self.manifest.segments.iter().enumerate() {
            let start = crate::unique_match(&self.matches, &segment.before, index, "before")?
                + anchor_units;
            let end = crate::unique_match(&self.matches, &segment.after, index, "after")?;
            if end < start {
                return Err(Error::AnchorOrder(index));
            }
            if end == start {
                continue;
            }
            let to_ms = |units: usize| {
                if mp3 {
                    units as u64 * FRAME_SAMPLES * 1000 / u64::from(rate)
                } else {
                    units as u64 / 8
                }
            };
            let end_ms = to_ms(end);
            if end_ms > u64::from(MAX_TIME_MS) {
                return Err(bad("local boundary exceeds 24 hours"));
            }
            intervals.push(LocalSegment {
                category: "sponsor".into(),
                start_ms: to_ms(start) as u32,
                end_ms: end_ms as u32,
            });
        }
        intervals.sort_by_key(|s| (s.start_ms, s.end_ms));
        if intervals
            .windows(2)
            .any(|pair| pair[0].end_ms > pair[1].start_ms)
        {
            return Err(Error::OverlappingSegments);
        }
        Ok(Resolution {
            version: self.manifest.version,
            episode_key: self.manifest.episode_key.clone(),
            segments: intervals,
        })
    }
}

/// Unchanged mono signed i16 8000 Hz samples; no resampling or mixing is performed.
/// Retains 16000 bytes plus manifest-sized match state, for inputs up to 24 hours.
pub struct PcmStreamResolver {
    matcher: Matcher,
    buffer: Vec<u8>,
    cursor: usize,
    samples: u64,
    until_window: usize,
}

impl PcmStreamResolver {
    pub fn new(episode_key: &str, manifest: &Manifest) -> Result<Self, Error> {
        Ok(Self {
            matcher: Matcher::new(episode_key, manifest, false)?,
            buffer: vec![0; ANCHOR_BYTES],
            cursor: 0,
            samples: 0,
            until_window: PCM_SAMPLES,
        })
    }

    /// Expected decoded PCM byte length, not compressed download length. Must be even.
    /// Enforces complete input even when a missing suffix ends at a valid sample boundary.
    pub fn with_expected_input_bytes(mut self, bytes: u64) -> Result<Self, Error> {
        if !bytes.is_multiple_of(2) {
            return Err(bad("expected PCM length must contain whole i16 samples"));
        }
        self.matcher
            .expect_input_bytes(bytes, self.samples * 2, MAX_PCM_SAMPLES * 2)?;
        Ok(self)
    }

    pub fn push(&mut self, samples: &[i16]) -> Result<Progress, Error> {
        self.push_inner(samples, None)
    }

    /// Returning `Break(())` cancels irreversibly. Callbacks run once per fingerprint
    /// and at the end of each push; use bounded chunks to control cancellation latency.
    pub fn push_with(
        &mut self,
        samples: &[i16],
        observer: &mut impl FnMut(StreamEvent) -> ControlFlow<()>,
    ) -> Result<Progress, Error> {
        self.push_inner(samples, Some(observer))
    }

    fn push_inner(
        &mut self,
        mut input: &[i16],
        mut observer: Observer<'_>,
    ) -> Result<Progress, Error> {
        self.matcher.begin_push()?;
        if input.len() as u64 > MAX_PCM_SAMPLES - self.samples {
            return Err(bad("PCM exceeds 24 hours"));
        }
        self.matcher
            .check_input_bytes((self.samples + input.len() as u64) * 2)?;
        while !input.is_empty() {
            let count = input.len().min(self.until_window);
            for sample in &input[..count] {
                let bytes = sample.to_le_bytes();
                self.buffer[self.cursor..self.cursor + 2].copy_from_slice(&bytes);
                self.cursor = (self.cursor + 2) % ANCHOR_BYTES;
            }
            self.samples += count as u64;
            self.until_window -= count;
            input = &input[count..];
            if self.until_window == 0 {
                if !self.matcher.matches.is_empty() || observer.is_some() {
                    let mut hash = Sha256::new();
                    hash.update(&self.buffer[self.cursor..]);
                    hash.update(&self.buffer[..self.cursor]);
                    self.matcher.record(
                        ExactClock::Pcm8kSamples,
                        (self.samples - PCM_SAMPLES as u64) as usize,
                        hash.finalize().into(),
                        &mut observer,
                    )?;
                }
                self.until_window = PCM_STRIDE;
            }
        }
        let progress = self.progress();
        emit(&mut observer, StreamEvent::Progress(progress))?;
        self.matcher.poisoned = false;
        Ok(progress)
    }

    pub fn progress(&self) -> Progress {
        Progress {
            clock: ExactClock::Pcm8kSamples,
            input_bytes: self.samples * 2,
            audio_units: self.samples,
            windows_hashed: self.matcher.windows,
            buffered_audio_bytes: self.buffer.len(),
        }
    }

    /// Consumes the resolver. Partial transport EOF must use `Incomplete`.
    pub fn finish(self, end: StreamEnd) -> Result<Resolution, Error> {
        self.matcher.check_end(end, self.samples * 2)?;
        self.matcher.resolve(PCM_SAMPLES, 8000, false)
    }
}

#[derive(Clone, Copy)]
enum Phase {
    Leading,
    TagHeader,
    TagBody {
        remaining: usize,
        header: [u8; 10],
        footer: bool,
    },
    TagFooter([u8; 10]),
    FrameHeader,
    FrameBody(mp3::FrameHeader),
    Trailer,
    Done,
}

/// Raw MPEG-1 Layer III envelopes, with the same framing rules and limits as `Mp3Audio`.
/// Does not decode or validate compressed payloads/CRCs. Retains at most nine frames
/// plus 128 raw tail bytes for batch-compatible trailing-tag detection.
pub struct Mp3StreamResolver {
    matcher: Matcher,
    phase: Phase,
    pending: Vec<u8>,
    frames: VecDeque<Vec<u8>>,
    frame_count: u64,
    sample_rate: u32,
    input_bytes: u64,
    metadata_bytes: usize,
    tail: [u8; 128],
    tail_len: usize,
}

impl Mp3StreamResolver {
    pub fn new(episode_key: &str, manifest: &Manifest) -> Result<Self, Error> {
        Ok(Self {
            matcher: Matcher::new(episode_key, manifest, true)?,
            phase: Phase::Leading,
            pending: Vec::with_capacity(MAX_FRAME_BYTES),
            frames: VecDeque::with_capacity(mp3::ANCHOR_FRAMES),
            frame_count: 0,
            sample_rate: 0,
            input_bytes: 0,
            metadata_bytes: 0,
            tail: [0; 128],
            tail_len: 0,
        })
    }

    /// Expected exact raw MP3 byte length, including metadata tags.
    /// Enforces complete input even when a missing suffix ends at a frame boundary.
    pub fn with_expected_input_bytes(mut self, bytes: u64) -> Result<Self, Error> {
        self.matcher
            .expect_input_bytes(bytes, self.input_bytes, mp3::MAX_MP3_BYTES as u64)?;
        Ok(self)
    }

    pub fn push(&mut self, bytes: &[u8]) -> Result<Progress, Error> {
        self.push_inner(bytes, None)
    }

    /// Metadata is skipped without buffering. Use bounded chunks for cancellation
    /// latency during large metadata tags, which have no fingerprint callbacks.
    pub fn push_with(
        &mut self,
        bytes: &[u8],
        observer: &mut impl FnMut(StreamEvent) -> ControlFlow<()>,
    ) -> Result<Progress, Error> {
        self.push_inner(bytes, Some(observer))
    }

    fn fill(&mut self, input: &mut &[u8], length: usize) -> bool {
        let count = (length - self.pending.len()).min(input.len());
        self.pending.extend_from_slice(&input[..count]);
        *input = &input[count..];
        self.pending.len() == length
    }

    fn retain_tail(&mut self, bytes: &[u8]) {
        if bytes.len() >= self.tail.len() {
            self.tail.copy_from_slice(&bytes[bytes.len() - 128..]);
            self.tail_len = 128;
        } else {
            let keep = self.tail_len.min(128 - bytes.len());
            self.tail
                .copy_within(self.tail_len - keep..self.tail_len, 0);
            self.tail[keep..keep + bytes.len()].copy_from_slice(bytes);
            self.tail_len = keep + bytes.len();
        }
    }

    fn add_metadata(&mut self, bytes: usize) -> Result<(), Error> {
        self.metadata_bytes += bytes;
        if self.metadata_bytes > mp3::MAX_METADATA_BYTES {
            return Err(bad("metadata exceeds 16 MiB"));
        }
        Ok(())
    }

    fn push_inner(
        &mut self,
        mut input: &[u8],
        mut observer: Observer<'_>,
    ) -> Result<Progress, Error> {
        self.matcher.begin_push()?;
        if input.len() as u64 > mp3::MAX_MP3_BYTES as u64 - self.input_bytes {
            return Err(bad("MP3 exceeds 512 MiB"));
        }
        self.matcher
            .check_input_bytes(self.input_bytes + input.len() as u64)?;
        self.input_bytes += input.len() as u64;
        self.retain_tail(input);
        loop {
            match self.phase {
                Phase::Leading => {
                    if !self.fill(&mut input, 3) {
                        break;
                    }
                    self.phase = if self.pending == b"ID3" {
                        Phase::TagHeader
                    } else {
                        Phase::FrameHeader
                    };
                }
                Phase::TagHeader => {
                    if !self.fill(&mut input, 10) {
                        break;
                    }
                    let (size, footer) = mp3::parse_id3_header(&self.pending)?;
                    self.add_metadata(10 + size + if footer { 10 } else { 0 })?;
                    let mut header = [0; 10];
                    header.copy_from_slice(&self.pending);
                    self.pending.clear();
                    self.phase = Phase::TagBody {
                        remaining: size,
                        header,
                        footer,
                    };
                }
                Phase::TagBody {
                    remaining,
                    header,
                    footer,
                } => {
                    let count = remaining.min(input.len());
                    input = &input[count..];
                    if count < remaining {
                        self.phase = Phase::TagBody {
                            remaining: remaining - count,
                            header,
                            footer,
                        };
                        break;
                    }
                    self.phase = if footer {
                        Phase::TagFooter(header)
                    } else {
                        Phase::Leading
                    };
                }
                Phase::TagFooter(header) => {
                    if !self.fill(&mut input, 10) {
                        break;
                    }
                    mp3::validate_id3_footer(&header, &self.pending)?;
                    self.pending.clear();
                    self.phase = Phase::Leading;
                }
                Phase::FrameHeader => {
                    if !self.fill(&mut input, 3) {
                        break;
                    }
                    if self.pending == b"TAG" {
                        self.add_metadata(128)?;
                        self.phase = Phase::Trailer;
                        continue;
                    }
                    if !self.fill(&mut input, 4) {
                        break;
                    }
                    let header = mp3::parse_frame_header(&self.pending)?;
                    if self.sample_rate != 0 && self.sample_rate != header.sample_rate {
                        return Err(bad("sample rate changes within MP3"));
                    }
                    self.sample_rate = header.sample_rate;
                    self.phase = Phase::FrameBody(header);
                }
                Phase::FrameBody(header) => {
                    if !self.fill(&mut input, header.len) {
                        break;
                    }
                    mp3::validate_frame(&self.pending)?;
                    self.frame_count += 1;
                    if self.frame_count * FRAME_SAMPLES * 1000
                        > u64::from(MAX_TIME_MS) * u64::from(self.sample_rate)
                    {
                        return Err(bad("MP3 exceeds 24 hours"));
                    }
                    let mut recycled = if self.frames.len() == mp3::ANCHOR_FRAMES {
                        self.frames.pop_front().expect("eight retained frames")
                    } else {
                        Vec::with_capacity(MAX_FRAME_BYTES)
                    };
                    recycled.clear();
                    self.frames
                        .push_back(std::mem::replace(&mut self.pending, recycled));
                    if self.frames.len() == mp3::ANCHOR_FRAMES
                        && (!self.matcher.matches.is_empty() || observer.is_some())
                    {
                        let mut hash = Sha256::new();
                        for frame in &self.frames {
                            hash.update(frame);
                        }
                        self.matcher.record(
                            ExactClock::Mp3Frames,
                            (self.frame_count - mp3::ANCHOR_FRAMES as u64) as usize,
                            hash.finalize().into(),
                            &mut observer,
                        )?;
                    }
                    self.phase = Phase::FrameHeader;
                }
                Phase::Trailer => {
                    if !self.fill(&mut input, 128) {
                        break;
                    }
                    self.pending.clear();
                    self.phase = Phase::Done;
                }
                Phase::Done => {
                    if !input.is_empty() {
                        return Err(bad("bytes follow trailing ID3v1 tag"));
                    }
                    break;
                }
            }
        }
        let progress = self.progress();
        emit(&mut observer, StreamEvent::Progress(progress))?;
        self.matcher.poisoned = false;
        Ok(progress)
    }

    pub fn progress(&self) -> Progress {
        Progress {
            clock: ExactClock::Mp3Frames,
            input_bytes: self.input_bytes,
            audio_units: self.frame_count,
            windows_hashed: self.matcher.windows,
            buffered_audio_bytes: self.pending.len()
                + self.frames.iter().map(Vec::len).sum::<usize>()
                + self.tail_len,
        }
    }

    pub fn finish(self, end: StreamEnd) -> Result<Resolution, Error> {
        self.matcher.check_end(end, self.input_bytes)?;
        if self.frame_count == 0 {
            return Err(bad("MP3 contains no frames"));
        }
        if !self.pending.is_empty() || !matches!(self.phase, Phase::FrameHeader | Phase::Done) {
            return Err(bad("truncated MP3 frame or metadata"));
        }
        // Batch parsing strips a trailing TAG before inspecting MPEG boundaries.
        if self.tail_len == 128
            && mp3::has_id3v1_tail(&self.tail)
            && !matches!(self.phase, Phase::Done)
        {
            return Err(bad(
                "trailing ID3v1 tag overlaps MP3 frame or leading metadata",
            ));
        }
        self.matcher
            .resolve(mp3::ANCHOR_FRAMES, self.sample_rate, true)
    }
}

#[cfg(test)]
mod limit_tests {
    use super::*;

    fn empty(version: u32) -> Manifest {
        Manifest {
            version,
            episode_key: if version == 0 {
                "demo".into()
            } else {
                "0".repeat(64)
            },
            segments: vec![],
        }
    }

    fn frame() -> Vec<u8> {
        let mut bytes = vec![0; 1440];
        bytes[..4].copy_from_slice(&[0xff, 0xfb, 0xe8, 0]);
        bytes
    }

    #[test]
    fn pcm_24_hour_limit_accepts_boundary_and_poisons_overflow() {
        let mut resolver = PcmStreamResolver::new("demo", &empty(0)).unwrap();
        resolver.samples = MAX_PCM_SAMPLES - 1;
        resolver.push(&[7]).unwrap();
        assert_eq!(resolver.progress().input_bytes, MAX_PCM_SAMPLES * 2);
        assert!(resolver.push(&[7]).is_err());
        assert!(resolver.push(&[]).is_err());
        assert!(resolver.finish(StreamEnd::Complete).is_err());
    }

    #[test]
    fn mp3_512_mib_and_24_hour_limits_poison_overflow() {
        let manifest = empty(1);
        let mut resolver = Mp3StreamResolver::new(&manifest.episode_key, &manifest).unwrap();
        resolver.input_bytes = mp3::MAX_MP3_BYTES as u64 - 1;
        resolver.push(&[0xff]).unwrap();
        assert!(resolver.push(&[0xfb]).is_err());
        assert!(resolver.finish(StreamEnd::Complete).is_err());

        let mut resolver = Mp3StreamResolver::new(&manifest.episode_key, &manifest).unwrap();
        resolver.frame_count = u64::from(MAX_TIME_MS) * 32000 / (FRAME_SAMPLES * 1000) - 1;
        resolver.push(&frame()).unwrap();
        assert!(resolver.push(&frame()).is_err());
        assert!(resolver.finish(StreamEnd::Complete).is_err());
    }

    #[test]
    fn maximum_frames_and_partial_ninth_keep_allocated_capacity_bounded() {
        let manifest = empty(1);
        let mut resolver = Mp3StreamResolver::new(&manifest.episode_key, &manifest).unwrap();
        let mut frame = vec![0; MAX_FRAME_BYTES];
        frame[..4].copy_from_slice(&[0xff, 0xfb, 0xea, 0]);
        for _ in 0..8 {
            resolver.push(&frame).unwrap();
        }
        for _ in 0..32 {
            resolver.push(&frame[..MAX_FRAME_BYTES - 1]).unwrap();
            assert_eq!(resolver.frames.len(), 8);
            assert_eq!(resolver.pending.len(), MAX_FRAME_BYTES - 1);
            let capacity = resolver.pending.capacity()
                + resolver.frames.iter().map(Vec::capacity).sum::<usize>()
                + resolver.tail.len();
            assert_eq!(capacity, 9 * MAX_FRAME_BYTES + 128);
            assert_eq!(resolver.frames.capacity(), 8);
            resolver.push(&frame[MAX_FRAME_BYTES - 1..]).unwrap();
        }
        resolver.finish(StreamEnd::Complete).unwrap();
    }

    #[test]
    fn metadata_limit_counts_both_leading_and_trailing_tags() {
        let manifest = empty(1);
        let mut resolver = Mp3StreamResolver::new(&manifest.episode_key, &manifest).unwrap();
        resolver.metadata_bytes = mp3::MAX_METADATA_BYTES - 127;
        resolver.push(&frame()).unwrap();
        assert!(resolver.push(b"TAG").is_err());
        assert!(resolver.finish(StreamEnd::Complete).is_err());
    }
}
