//! Exact anchors on the encoded MPEG-1 Layer III frame clock, not decoded playback time.

use std::{collections::HashMap, fs::File, io::Read, path::Path};

use sha2::{Digest, Sha256};

use crate::{
    Error, LocalSegment, MAX_TIME_MS, MP3_ALGORITHM, Manifest, Match, Resolution, Segment,
};

pub const MAX_MP3_BYTES: usize = 512 * 1024 * 1024;
pub const MAX_METADATA_BYTES: usize = 16 * 1024 * 1024;
pub const ANCHOR_FRAMES: usize = 8;
const SAMPLES_PER_FRAME: u64 = 1152;

/// Frame envelopes are validated without decoding audio or checking compressed payloads/CRCs.
/// Leading ID3v2 and trailing ID3v1 tags do not belong to the encoded frame clock.
#[derive(Debug, Clone)]
pub struct Mp3Audio {
    bytes: Vec<u8>,
    boundaries: Vec<usize>,
    sample_rate: u32,
}

impl Mp3Audio {
    /// Requires a regular file no larger than 512 MiB and rejects size changes during reading.
    pub fn read_mp3(path: impl AsRef<Path>) -> Result<Self, Error> {
        let path = path.as_ref();
        // Opening a FIFO can block before the opened-handle checks are reachable.
        let path_metadata =
            std::fs::metadata(path).map_err(|e| bad_audio(&format!("cannot inspect MP3: {e}")))?;
        if !path_metadata.is_file() {
            return Err(bad_audio("MP3 input must be a regular file"));
        }
        if path_metadata.len() > MAX_MP3_BYTES as u64 {
            return Err(bad_audio("MP3 exceeds 512 MiB"));
        }
        let mut file = File::open(path).map_err(|e| bad_audio(&format!("cannot open MP3: {e}")))?;
        let metadata = file.metadata().map_err(|e| bad_audio(&e.to_string()))?;
        if !metadata.is_file() {
            return Err(bad_audio("MP3 input must be a regular file"));
        }
        if metadata.len() > MAX_MP3_BYTES as u64 {
            return Err(bad_audio("MP3 exceeds 512 MiB"));
        }
        let length = metadata.len() as usize;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(length)
            .map_err(|_| bad_audio("MP3 allocation failed"))?;
        bytes.resize(length, 0);
        file.read_exact(&mut bytes)
            .map_err(|e| bad_audio(&format!("cannot read MP3: {e}")))?;
        let mut extra = [0];
        if file
            .read(&mut extra)
            .map_err(|e| bad_audio(&format!("cannot read MP3: {e}")))?
            != 0
        {
            return Err(bad_audio("MP3 size changed while reading"));
        }
        Self::from_owned_bytes(bytes)
    }

    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, Error> {
        Self::read_mp3(path)
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_MP3_BYTES {
            return Err(bad_audio("MP3 exceeds 512 MiB"));
        }
        let mut owned = Vec::new();
        owned
            .try_reserve_exact(bytes.len())
            .map_err(|_| bad_audio("MP3 allocation failed"))?;
        owned.extend_from_slice(bytes);
        Self::from_owned_bytes(owned)
    }

    fn from_owned_bytes(bytes: Vec<u8>) -> Result<Self, Error> {
        if bytes.len() > MAX_MP3_BYTES {
            return Err(bad_audio("MP3 exceeds 512 MiB"));
        }
        let (mut offset, audio_end) = audio_extent(&bytes)?;
        let mut boundaries = Vec::new();
        let mut sample_rate = 0;
        while offset < audio_end {
            let header = bytes
                .get(offset..offset + 4)
                .filter(|_| offset + 4 <= audio_end)
                .ok_or_else(|| bad_audio("truncated MPEG header"))?;
            let info = parse_frame_header(header)?;
            let rate = info.sample_rate;
            if sample_rate != 0 && sample_rate != rate {
                return Err(bad_audio("sample rate changes within MP3"));
            }
            sample_rate = rate;
            let frame_len = info.len;
            let end = offset
                .checked_add(frame_len)
                .ok_or_else(|| bad_audio("frame offset overflow"))?;
            if end > audio_end {
                return Err(bad_audio("truncated MPEG frame"));
            }
            let frame = &bytes[offset..end];
            validate_frame(frame)?;
            boundaries
                .try_reserve(1)
                .map_err(|_| bad_audio("frame index allocation failed"))?;
            boundaries.push(offset);
            if boundaries.len() as u64 * SAMPLES_PER_FRAME * 1000
                > u64::from(MAX_TIME_MS) * u64::from(rate)
            {
                return Err(bad_audio("MP3 exceeds 24 hours"));
            }
            offset = end;
        }
        if boundaries.is_empty() {
            return Err(bad_audio("MP3 contains no frames"));
        }
        boundaries
            .try_reserve(1)
            .map_err(|_| bad_audio("frame index allocation failed"))?;
        boundaries.push(offset);
        Ok(Self {
            bytes,
            boundaries,
            sample_rate,
        })
    }

    pub fn frame_count(&self) -> usize {
        self.boundaries.len() - 1
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Boundary indices include the exclusive end of the stream; milliseconds are floored.
    pub fn boundary_ms(&self, frame: usize) -> Result<u32, Error> {
        if frame > self.frame_count() {
            return Err(bad_audio("frame boundary is outside MP3"));
        }
        Ok((frame as u64 * SAMPLES_PER_FRAME * 1000 / u64::from(self.sample_rate)) as u32)
    }

    /// Hashes eight whole raw frames beginning at `start_frame`; metadata is excluded.
    pub fn boundary_anchor(&self, start_frame: usize) -> Result<String, Error> {
        Ok(crate::digest_hex(self.anchor_bytes(start_frame)?))
    }

    /// Returns anchors immediately before `start_frame` and after exclusive `end_frame`.
    pub fn boundary_anchors(
        &self,
        start_frame: usize,
        end_frame: usize,
    ) -> Result<(String, String), Error> {
        let before = start_frame
            .checked_sub(ANCHOR_FRAMES)
            .ok_or_else(|| bad_audio("interval needs eight preceding frames"))?;
        if end_frame < start_frame {
            return Err(bad_audio("frame boundaries are reversed"));
        }
        Ok((
            self.boundary_anchor(before)?,
            self.boundary_anchor(end_frame)?,
        ))
    }

    fn anchor_bytes(&self, frame: usize) -> Result<&[u8], Error> {
        let end = frame
            .checked_add(ANCHOR_FRAMES)
            .filter(|end| *end <= self.frame_count())
            .ok_or_else(|| bad_audio("anchor needs eight whole frames"))?;
        Ok(&self.bytes[self.boundaries[frame]..self.boundaries[end]])
    }

    /// Rejects times that do not exactly name an encoded frame boundary.
    pub fn frame_index_for_ms(&self, ms: u32) -> Result<usize, Error> {
        let index = (u64::from(ms) * u64::from(self.sample_rate)).div_ceil(SAMPLES_PER_FRAME * 1000)
            as usize;
        if self.boundary_ms(index)? != ms {
            return Err(bad_audio(
                "milliseconds must align to the encoded MP3 frame clock",
            ));
        }
        Ok(index)
    }
}

/// Marks a positive interval whose milliseconds exactly match encoded frame boundaries.
pub fn mark(
    audio: &Mp3Audio,
    episode_key: &str,
    start_ms: u32,
    end_ms: u32,
) -> Result<Manifest, Error> {
    crate::validate_versioned_key(1, episode_key)?;
    mark_frames(
        audio,
        episode_key,
        audio.frame_index_for_ms(start_ms)?,
        audio.frame_index_for_ms(end_ms)?,
    )
}

/// Requires eight adjacent frames on each side and globally unique anchors.
pub fn mark_frames(
    audio: &Mp3Audio,
    episode_key: &str,
    start_frame: usize,
    end_frame: usize,
) -> Result<Manifest, Error> {
    crate::validate_versioned_key(1, episode_key)?;
    if end_frame <= start_frame {
        return Err(bad_audio("interval must have positive frame length"));
    }
    let (before, after) = audio.boundary_anchors(start_frame, end_frame)?;
    let manifest = Manifest {
        version: 1,
        episode_key: episode_key.into(),
        segments: vec![Segment {
            category: "sponsor".into(),
            start_ms: audio.boundary_ms(start_frame)?,
            end_ms: audio.boundary_ms(end_frame)?,
            algorithm: MP3_ALGORITHM.into(),
            before,
            after,
        }],
    };
    resolve(audio, episode_key, &manifest)?;
    Ok(manifest)
}

/// Resolves every anchor across the entire stream; reference times are never a fallback.
/// Adjacent anchors represent an absent insertion and produce no local interval.
pub fn resolve(
    audio: &Mp3Audio,
    episode_key: &str,
    manifest: &Manifest,
) -> Result<Resolution, Error> {
    manifest.validate()?;
    crate::validate_versioned_key(1, episode_key)?;
    if manifest.version != 1
        || manifest
            .segments
            .iter()
            .any(|s| s.algorithm != MP3_ALGORITHM)
    {
        return Err(crate::invalid(
            "MP3 resolver requires version 1 MP3 anchors",
        ));
    }
    if manifest.episode_key != episode_key {
        return Err(Error::EpisodeMismatch);
    }
    let mut matches = HashMap::<[u8; 32], Match>::new();
    for segment in &manifest.segments {
        matches
            .entry(crate::decode_digest(&segment.before)?)
            .or_default();
        matches
            .entry(crate::decode_digest(&segment.after)?)
            .or_default();
    }
    if !matches.is_empty()
        && let Some(last) = audio.frame_count().checked_sub(ANCHOR_FRAMES)
    {
        // Uniqueness includes late duplicates, even after all requested anchors have matched.
        for index in 0..=last {
            let hash: [u8; 32] = Sha256::digest(audio.anchor_bytes(index)?).into();
            if let Some(found) = matches.get_mut(&hash) {
                *found = match found {
                    Match::Missing => Match::Unique(index),
                    _ => Match::Ambiguous,
                };
            }
        }
    }
    let mut intervals = Vec::new();
    for (index, segment) in manifest.segments.iter().enumerate() {
        let start =
            crate::unique_match(&matches, &segment.before, index, "before")? + ANCHOR_FRAMES;
        let end = crate::unique_match(&matches, &segment.after, index, "after")?;
        if end < start {
            return Err(Error::AnchorOrder(index));
        }
        if end == start {
            continue;
        }
        intervals.push(LocalSegment {
            category: "sponsor".into(),
            start_ms: audio.boundary_ms(start)?,
            end_ms: audio.boundary_ms(end)?,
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
        version: 1,
        episode_key: episode_key.into(),
        segments: intervals,
    })
}

#[derive(Clone, Copy)]
pub(crate) struct FrameHeader {
    pub len: usize,
    pub sample_rate: u32,
}

pub(crate) fn parse_frame_header(header: &[u8]) -> Result<FrameHeader, Error> {
    if header.len() < 4 {
        return Err(bad_audio("truncated MPEG header"));
    }
    if header[0] != 0xff || header[1] & 0xe0 != 0xe0 {
        return Err(bad_audio("invalid MPEG frame sync"));
    }
    if (header[1] >> 3) & 3 != 3 || (header[1] >> 1) & 3 != 1 {
        return Err(bad_audio("expected MPEG-1 Layer III"));
    }
    let bitrate_index = (header[2] >> 4) as usize;
    let rate_index = ((header[2] >> 2) & 3) as usize;
    const BITRATES: [usize; 16] = [
        0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0,
    ];
    const RATES: [u32; 3] = [44_100, 48_000, 32_000];
    if bitrate_index == 0 || bitrate_index == 15 || rate_index == 3 || header[3] & 3 == 2 {
        return Err(bad_audio("free-format or reserved MPEG header"));
    }
    let sample_rate = RATES[rate_index];
    Ok(FrameHeader {
        len: 144_000 * BITRATES[bitrate_index] / sample_rate as usize
            + usize::from((header[2] >> 1) & 1),
        sample_rate,
    })
}

pub(crate) fn validate_frame(frame: &[u8]) -> Result<(), Error> {
    let header = parse_frame_header(frame)?;
    if frame.len() != header.len {
        return Err(bad_audio("truncated MPEG frame"));
    }
    let crc_bytes = if frame[1] & 1 == 0 { 2 } else { 0 };
    let side_bytes = if frame[3] >> 6 == 3 { 17 } else { 32 };
    let xing_offset = 4 + side_bytes;
    // Both CRC-offset conventions must reject unsupported seek headers.
    if [xing_offset, xing_offset + crc_bytes]
        .into_iter()
        .any(|offset| {
            frame
                .get(offset..offset + 4)
                .is_some_and(|s| s == b"Xing" || s == b"Info")
        })
        || [36, 36 + crc_bytes]
            .into_iter()
            .any(|offset| frame.get(offset..offset + 4) == Some(b"VBRI"))
    {
        return Err(bad_audio("Xing/Info/VBRI seek headers are unsupported"));
    }
    Ok(())
}

pub(crate) fn parse_id3_header(header: &[u8]) -> Result<(usize, bool), Error> {
    if header.len() != 10 || &header[..3] != b"ID3" {
        return Err(bad_audio("truncated ID3 header"));
    }
    let allowed_flags = match header[3] {
        2 => 0xc0,
        3 => 0xe0,
        4 => 0xf0,
        _ => return Err(bad_audio("unsupported ID3 version")),
    };
    if header[4] == 0xff
        || header[5] & !allowed_flags != 0
        || header[6..10].iter().any(|b| b & 0x80 != 0)
    {
        return Err(bad_audio("invalid ID3 header"));
    }
    let size = header[6..10]
        .iter()
        .fold(0usize, |n, b| (n << 7) | usize::from(*b));
    Ok((size, header[3] == 4 && header[5] & 0x10 != 0))
}

pub(crate) fn validate_id3_footer(header: &[u8], footer: &[u8]) -> Result<(), Error> {
    if footer.len() != 10 || &footer[..3] != b"3DI" || footer[3..] != header[3..] {
        return Err(bad_audio("invalid ID3 footer"));
    }
    Ok(())
}

pub(crate) fn has_id3v1_tail(bytes: &[u8]) -> bool {
    bytes
        .len()
        .checked_sub(128)
        .is_some_and(|offset| bytes.get(offset..offset + 3) == Some(b"TAG"))
}

fn audio_extent(bytes: &[u8]) -> Result<(usize, usize), Error> {
    let mut start = 0;
    let mut end = bytes.len();
    let mut metadata = 0;
    if has_id3v1_tail(bytes) {
        end -= 128;
        metadata += 128;
    }
    while bytes.get(start..start + 3) == Some(b"ID3") {
        let header = bytes
            .get(start..start + 10)
            .filter(|_| start + 10 <= end)
            .ok_or_else(|| bad_audio("truncated ID3 header"))?;
        let (size, footer) = parse_id3_header(header)?;
        let tag_len = 10 + size + if footer { 10 } else { 0 };
        metadata += tag_len;
        if metadata > MAX_METADATA_BYTES {
            return Err(bad_audio("metadata exceeds 16 MiB"));
        }
        if tag_len > end - start {
            return Err(bad_audio("truncated ID3 tag"));
        }
        if footer {
            let actual = &bytes[start + 10 + size..start + tag_len];
            validate_id3_footer(header, actual)?;
        }
        start += tag_len;
    }
    Ok((start, end))
}

fn bad_audio(message: &str) -> Error {
    Error::InvalidAudio(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(id: u32) -> Vec<u8> {
        let mut bytes = vec![0; 417];
        bytes[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0]);
        bytes[100..104].copy_from_slice(&id.to_le_bytes());
        bytes
    }

    fn stream(count: u32) -> Vec<u8> {
        (0..count).flat_map(frame).collect()
    }

    const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn resolves_edited_rendition_without_using_reference_times_or_filling_absent_ads() {
        let audio = Mp3Audio::from_bytes(&stream(80)).unwrap();
        let manifest = mark_frames(&audio, KEY, 20, 40).unwrap();
        let edited: Vec<u8> = (5..20).chain(30..80).flat_map(frame).collect();
        let local = Mp3Audio::from_bytes(&edited).unwrap();
        let result = resolve(&local, KEY, &manifest).unwrap();
        assert_eq!(
            (result.segments[0].start_ms, result.segments[0].end_ms),
            (391, 653)
        );
        let removed: Vec<u8> = (5..20).chain(40..80).flat_map(frame).collect();
        assert!(
            resolve(&Mp3Audio::from_bytes(&removed).unwrap(), KEY, &manifest)
                .unwrap()
                .segments
                .is_empty()
        );
    }

    #[test]
    fn missing_changed_and_late_duplicate_anchors_fail_closed() {
        let original = stream(80);
        let audio = Mp3Audio::from_bytes(&original).unwrap();
        let manifest = mark_frames(&audio, KEY, 20, 40).unwrap();
        for repeated in [12..20, 40..48] {
            let mut local = original.clone();
            local.extend(repeated.flat_map(frame));
            let duplicate = Mp3Audio::from_bytes(&local).unwrap();
            assert!(matches!(
                resolve(&duplicate, KEY, &manifest),
                Err(Error::AmbiguousAnchor { .. })
            ));
            assert!(matches!(
                mark_frames(&duplicate, KEY, 20, 40),
                Err(Error::AmbiguousAnchor { .. })
            ));
        }
        let mut changed = original.clone();
        changed[12 * 417 + 100] ^= 1;
        assert!(matches!(
            resolve(&Mp3Audio::from_bytes(&changed).unwrap(), KEY, &manifest),
            Err(Error::MissingAnchor { side: "before", .. })
        ));
        let short = Mp3Audio::from_bytes(&stream(7)).unwrap();
        assert!(matches!(
            resolve(&short, KEY, &manifest),
            Err(Error::MissingAnchor { .. })
        ));
    }

    #[test]
    fn empty_manifests_work_but_wrong_keys_algorithms_and_versions_do_not() {
        let audio = Mp3Audio::from_bytes(&stream(40)).unwrap();
        let empty = Manifest {
            version: 1,
            episode_key: KEY.into(),
            segments: vec![],
        };
        assert!(resolve(&audio, KEY, &empty).unwrap().segments.is_empty());
        let other = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        assert!(matches!(
            resolve(&audio, other, &empty),
            Err(Error::EpisodeMismatch)
        ));
        assert!(resolve(&audio, "bad", &empty).is_err());
        let mut wrong_version = empty.clone();
        wrong_version.version = 0;
        assert!(resolve(&audio, KEY, &wrong_version).is_err());
        let mut wrong_algorithm = mark_frames(&audio, KEY, 8, 20).unwrap();
        wrong_algorithm.segments[0].algorithm = crate::ALGORITHM.into();
        wrong_algorithm.segments[0].start_ms = 1000;
        wrong_algorithm.segments[0].end_ms = 2000;
        assert!(resolve(&audio, KEY, &wrong_algorithm).is_err());
    }

    #[test]
    fn reversed_overlapping_and_invalid_mark_boundaries_fail_closed() {
        let audio = Mp3Audio::from_bytes(&stream(80)).unwrap();
        let first = mark_frames(&audio, KEY, 20, 40).unwrap();
        let mut reversed = first.clone();
        let segment = &mut reversed.segments[0];
        std::mem::swap(&mut segment.before, &mut segment.after);
        assert!(matches!(
            resolve(&audio, KEY, &reversed),
            Err(Error::AnchorOrder(0))
        ));
        let mut overlapping = first;
        overlapping
            .segments
            .push(mark_frames(&audio, KEY, 30, 50).unwrap().segments.remove(0));
        assert!(matches!(
            resolve(&audio, KEY, &overlapping),
            Err(Error::OverlappingSegments)
        ));
        for (start, end) in [
            (7, 20),
            (20, 73),
            (20, 20),
            (40, 20),
            (usize::MAX, usize::MAX),
        ] {
            assert!(mark_frames(&audio, KEY, start, end).is_err());
        }
        assert!(mark(&audio, KEY, 209, 522).is_err());
    }

    #[test]
    fn marks_and_resolves_exact_whole_frame_anchors() {
        let audio = Mp3Audio::from_bytes(&stream(80)).unwrap();
        assert_eq!(
            audio.boundary_anchor(0).unwrap(),
            "5ced2be6096d46dadb2bccc3ef424f0c168688d60723f0a7e6b92f1da83d3115"
        );
        let manifest = mark_frames(&audio, KEY, 8, 20).unwrap();
        assert_eq!(manifest.version, 1);
        assert_eq!(manifest.segments[0].algorithm, crate::MP3_ALGORITHM);
        assert_eq!(
            (manifest.segments[0].start_ms, manifest.segments[0].end_ms),
            (208, 522)
        );
        assert_eq!(mark(&audio, KEY, 208, 522).unwrap(), manifest);
        let result = resolve(&audio, KEY, &manifest).unwrap();
        assert_eq!(
            (result.segments[0].start_ms, result.segments[0].end_ms),
            (208, 522)
        );
        assert!(audio.boundary_anchor(73).is_err());
        assert!(audio.boundary_anchor(usize::MAX).is_err());
    }

    #[test]
    fn rejects_malformed_unsupported_and_truncated_streams_without_resync() {
        for header in [
            [0x00, 0xfb, 0x90, 0],
            [0xff, 0xf3, 0x90, 0],
            [0xff, 0xeb, 0x90, 0],
            [0xff, 0xff, 0x90, 0],
            [0xff, 0xfb, 0x00, 0],
            [0xff, 0xfb, 0xf0, 0],
            [0xff, 0xfb, 0x9c, 0],
            [0xff, 0xfb, 0x90, 2],
        ] {
            let mut bytes = frame(0);
            bytes[..4].copy_from_slice(&header);
            bytes.extend(frame(1));
            assert!(Mp3Audio::from_bytes(&bytes).is_err(), "{header:?}");
        }
        let bytes = stream(2);
        for length in 0..bytes.len() {
            if length != 417 {
                assert!(
                    Mp3Audio::from_bytes(&bytes[..length]).is_err(),
                    "length {length}"
                );
            }
        }
        let mut trailing_junk = bytes.clone();
        trailing_junk.push(0);
        assert!(Mp3Audio::from_bytes(&trailing_junk).is_err());
        let mut mixed_rate = bytes;
        mixed_rate[417 + 2] = 0x94;
        assert!(Mp3Audio::from_bytes(&mixed_rate).is_err());
    }

    #[test]
    fn accepts_supported_sample_rates_padding_crc_and_variable_bitrates() {
        for (rate_header, lengths, rate, end_ms) in [
            (0x90, [417, 418], 44_100, 52),
            (0x94, [384, 385], 48_000, 48),
            (0x98, [576, 577], 32_000, 72),
        ] {
            let mut bytes = Vec::new();
            for (padding, length) in lengths.into_iter().enumerate() {
                let mut raw = vec![0; length];
                raw[..4].copy_from_slice(&[0xff, 0xfa, rate_header | ((padding as u8) << 1), 0xc0]);
                bytes.extend(raw);
            }
            let audio = Mp3Audio::from_bytes(&bytes).unwrap();
            assert_eq!(audio.sample_rate(), rate);
            assert_eq!(audio.boundary_ms(2).unwrap(), end_ms);
            for frame in 0..=2 {
                assert_eq!(
                    audio
                        .frame_index_for_ms(audio.boundary_ms(frame).unwrap())
                        .unwrap(),
                    frame
                );
            }
        }
        let mut variable = frame(0);
        let mut higher_bitrate = vec![0; 522];
        higher_bitrate[..4].copy_from_slice(&[0xff, 0xfb, 0xa0, 0]);
        variable.extend(higher_bitrate);
        assert_eq!(Mp3Audio::from_bytes(&variable).unwrap().frame_count(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn file_reader_rejects_special_paths_before_opening() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("socket");
        let _socket = std::os::unix::net::UnixListener::bind(&path).unwrap();
        assert!(
            matches!(Mp3Audio::read_mp3(&path), Err(Error::InvalidAudio(message)) if message.contains("regular file"))
        );
    }

    #[test]
    fn file_reader_requires_a_regular_file() {
        let directory = tempfile::tempdir().unwrap();
        assert!(
            matches!(Mp3Audio::read_mp3(directory.path()), Err(Error::InvalidAudio(message)) if message.contains("regular file"))
        );
    }

    #[test]
    fn rejects_invalid_metadata_and_resource_excess_before_parsing() {
        for tag in [
            b"ID3".as_slice(),
            b"ID3\x05\x00\x00\x00\x00\x00\x00",
            b"ID3\x03\x00\x01\x00\x00\x00\x00",
            b"ID3\x03\x00\x00\x80\x00\x00\x00",
            b"ID3\x03\x00\x00\x00\x00\x01\x00",
            b"ID3\x04\x00\x10\x00\x00\x00\x00bad\x04\x00\x10\x00\x00\x00\x00",
            b"ID3\x04\x00\x00\x08\x00\x00\x00",
            b"APETAGEX",
        ] {
            let mut bytes = tag.to_vec();
            bytes.extend(frame(0));
            assert!(Mp3Audio::from_bytes(&bytes).is_err(), "{tag:?}");
        }
        let file = tempfile::NamedTempFile::new().unwrap();
        file.as_file().set_len(MAX_MP3_BYTES as u64 + 1).unwrap();
        assert!(Mp3Audio::read_mp3(file.path()).is_err());
        assert!(Mp3Audio::read_mp3(file.path().with_extension("missing")).is_err());
    }

    #[test]
    fn rejects_seek_headers_in_any_frame() {
        for crc in [false, true] {
            for mono in [false, true] {
                let crc_bytes = if crc { 2 } else { 0 };
                let side_bytes = if mono { 17 } else { 32 };
                for (marker, offsets) in [
                    (b"Xing", [4 + side_bytes, 4 + side_bytes + crc_bytes]),
                    (b"Info", [4 + side_bytes, 4 + side_bytes + crc_bytes]),
                    (b"VBRI", [36, 36 + crc_bytes]),
                ] {
                    for offset in offsets {
                        let mut bytes = stream(2);
                        bytes[417 + 1] = if crc { 0xfa } else { 0xfb };
                        bytes[417 + 3] = if mono { 0xc0 } else { 0 };
                        bytes[417 + offset..417 + offset + 4].copy_from_slice(marker);
                        assert!(
                            Mp3Audio::from_bytes(&bytes).is_err(),
                            "{marker:?} offset {offset}, crc {crc}, mono {mono}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn excludes_bounded_id3_tags_from_frame_clock() {
        let mut tagged =
            b"ID3\x04\x00\x10\x00\x00\x00\x04junk3DI\x04\x00\x10\x00\x00\x00\x04".to_vec();
        tagged.extend(stream(40));
        let mut id3v1 = vec![0xff; 128];
        id3v1[..3].copy_from_slice(b"TAG");
        tagged.extend(id3v1);
        let audio = Mp3Audio::from_bytes(&tagged).unwrap();
        assert_eq!(audio.frame_count(), 40);
        assert_eq!(audio.boundary_ms(40).unwrap(), 1044);
        assert_eq!(
            audio.boundary_anchor(0).unwrap(),
            "5ced2be6096d46dadb2bccc3ef424f0c168688d60723f0a7e6b92f1da83d3115"
        );
        let mut file = tempfile::NamedTempFile::new().unwrap();
        std::io::Write::write_all(&mut file, &tagged).unwrap();
        assert_eq!(Mp3Audio::from_file(file.path()).unwrap().frame_count(), 40);
        for version in [2, 3, 4] {
            let mut basic = vec![b'I', b'D', b'3', version, 0, 0, 0, 0, 0, 0];
            basic.extend(stream(40));
            assert_eq!(Mp3Audio::from_bytes(&basic).unwrap().frame_count(), 40);
        }
    }

    #[test]
    fn parses_frame_clock_and_rejects_non_boundary_times() {
        let audio = Mp3Audio::from_bytes(&stream(40)).unwrap();
        assert_eq!(audio.frame_count(), 40);
        assert_eq!(audio.sample_rate(), 44_100);
        assert_eq!(audio.boundary_ms(8).unwrap(), 208);
        assert_eq!(audio.boundary_ms(40).unwrap(), 1044);
        assert_eq!(audio.frame_index_for_ms(208).unwrap(), 8);
        assert!(audio.frame_index_for_ms(209).is_err());
        assert!(audio.boundary_ms(41).is_err());
        assert!(audio.boundary_ms(usize::MAX).is_err());
    }
}
