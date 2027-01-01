mod common;

use std::{ops::ControlFlow, time::Instant};

use sha2::{Digest, Sha256};
use soundskip::{
    Error, Manifest, PcmAudio, Resolution, mark, mark_pcm_v1, mp3,
    stream::{
        ExactClock, Fingerprint, Mp3StreamResolver, PcmStreamResolver, StreamEnd, StreamEvent,
    },
};

const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn empty_mp3() -> Manifest {
    Manifest {
        version: 1,
        episode_key: KEY.into(),
        segments: vec![],
    }
}

fn next(seed: &mut u32) -> u32 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 17;
    *seed ^= *seed << 5;
    *seed
}

fn frame(id: u32, rate: u8) -> Vec<u8> {
    let bitrate = [1, 4, 9, 14][id as usize % 4];
    let kbps = [32, 56, 128, 320][id as usize % 4];
    let hz = [44100, 48000, 32000][rate as usize];
    let padding = id as usize % 2;
    let mut bytes = vec![0; 144000 * kbps / hz + padding];
    bytes[..4].copy_from_slice(&[
        0xff,
        if id.is_multiple_of(2) { 0xfb } else { 0xfa },
        (bitrate << 4) | (rate << 2) | ((padding as u8) << 1),
        if id.is_multiple_of(3) { 0xc0 } else { 0 },
    ]);
    bytes[80..84].copy_from_slice(&id.to_le_bytes());
    bytes
}

fn frames(range: impl IntoIterator<Item = u32>, rate: u8) -> Vec<u8> {
    range.into_iter().flat_map(|id| frame(id, rate)).collect()
}

fn stream_pcm(samples: &[i16], manifest: &Manifest, mut seed: u32) -> Result<Resolution, Error> {
    let mut resolver = PcmStreamResolver::new(&manifest.episode_key, manifest)?;
    resolver.push(&[])?;
    let mut start = 0;
    while start < samples.len() {
        let end = (start + 1 + next(&mut seed) as usize % 9871).min(samples.len());
        let progress = resolver.push(&samples[start..end])?;
        assert!(progress.buffered_audio_bytes <= 16000);
        start = end;
    }
    resolver.finish(StreamEnd::Complete)
}

fn stream_mp3(bytes: &[u8], manifest: &Manifest, mut seed: u32) -> Result<Resolution, Error> {
    let mut resolver = Mp3StreamResolver::new(KEY, manifest)?;
    resolver.push(&[])?;
    let mut start = 0;
    while start < bytes.len() {
        let end = (start + 1 + next(&mut seed) as usize % 2017).min(bytes.len());
        let progress = resolver.push(&bytes[start..end])?;
        assert!(progress.buffered_audio_bytes <= 9 * 1441 + 128);
        start = end;
    }
    resolver.finish(StreamEnd::Complete)
}

fn same(actual: Result<Resolution, Error>, expected: Result<Resolution, Error>) {
    assert_eq!(
        actual.map_err(|e| e.to_string()),
        expected.map_err(|e| e.to_string())
    );
}

#[test]
fn pcm_random_chunks_preserve_v0_v1_grid_and_endianness() {
    for version in [0, 1] {
        let mut manifest = common::fixture();
        if version == 1 {
            manifest.version = 1;
            manifest.episode_key = KEY.into();
        }
        for (prefix, gap) in [(0, 0), (500, 10), (1000, 2000), (1001, 700)] {
            let mut samples = common::samples(prefix, gap);
            samples.extend([-32768, 32767, -1, 256, -256]);
            for seed in 1..=9 {
                same(
                    stream_pcm(&samples, &manifest, seed),
                    soundskip::resolve(
                        &PcmAudio::from_samples(&samples),
                        &manifest.episode_key,
                        &manifest,
                    ),
                );
            }
        }
    }
}

#[test]
fn pcm_late_duplicates_missing_and_reversed_anchors_fail_closed() {
    let manifest = common::fixture();
    for side in [1, 2] {
        let mut resolver = PcmStreamResolver::new("demo", &manifest).unwrap();
        resolver.push(&common::samples(1000, 2000)).unwrap();
        resolver.push(&vec![9; 8000 * 3]).unwrap();
        resolver.push(&common::anchor(side)).unwrap();
        assert!(matches!(
            resolver.finish(StreamEnd::Complete),
            Err(Error::AmbiguousAnchor { .. })
        ));
    }
    let mut truncated = common::samples(1000, 2000);
    truncated.pop();
    let reversed: Vec<_> = common::anchor(2)
        .into_iter()
        .chain(common::anchor(1))
        .collect();
    for samples in [truncated, reversed, vec![]] {
        same(
            stream_pcm(&samples, &manifest, 11),
            soundskip::resolve(&PcmAudio::from_samples(&samples), "demo", &manifest),
        );
    }
    let mut off_grid = common::samples(1000, 2000);
    off_grid.push(17);
    off_grid.extend(common::anchor(1));
    same(
        stream_pcm(&off_grid, &manifest, 1),
        soundskip::resolve(&PcmAudio::from_samples(&off_grid), "demo", &manifest),
    );
}

#[test]
fn pcm_multiple_segments_zero_gaps_overlap_and_order_match_batch() {
    let samples: Vec<_> = (1..=7).flat_map(common::anchor).collect();
    let audio = PcmAudio::from_samples(&samples);
    let mut manifest = mark(&audio, "demo", 1000, 3000).unwrap();
    manifest
        .segments
        .extend(mark(&audio, "demo", 4000, 6000).unwrap().segments);
    manifest.segments.reverse();
    same(
        stream_pcm(&samples, &manifest, 19),
        soundskip::resolve(&audio, "demo", &manifest),
    );
    let removed: Vec<_> = [1, 4, 5, 6, 7]
        .into_iter()
        .flat_map(common::anchor)
        .collect();
    same(
        stream_pcm(&removed, &manifest, 19),
        soundskip::resolve(&PcmAudio::from_samples(&removed), "demo", &manifest),
    );
    manifest
        .segments
        .extend(mark(&audio, "demo", 2000, 6000).unwrap().segments);
    assert!(matches!(
        stream_pcm(&samples, &manifest, 19),
        Err(Error::OverlappingSegments)
    ));
}

#[test]
fn mp3_random_chunks_preserve_all_supported_rates_variable_lengths_crc_and_tags() {
    for rate in 0..3 {
        let reference = frames(0..100, rate);
        let audio = mp3::Mp3Audio::from_bytes(&reference).unwrap();
        let manifest = mp3::mark_frames(&audio, KEY, 20, 40).unwrap();
        let tagged_prefix = b"ID3\x04\x00\x10\x00\x00\x00\x04junk3DI\x04\x00\x10\x00\x00\x00\x04ID3\x03\0\0\0\0\0\0";
        for middle in [20..40, 30..40, 40..40] {
            let mut bytes = tagged_prefix.to_vec();
            bytes.extend(frames((5..20).chain(middle).chain(40..100), rate));
            bytes.extend(b"TAG");
            bytes.extend([0xff; 125]);
            let batch = mp3::Mp3Audio::from_bytes(&bytes).unwrap();
            for seed in 1..=20 {
                same(
                    stream_mp3(&bytes, &manifest, seed),
                    mp3::resolve(&batch, KEY, &manifest),
                );
            }
        }
        let mut resolver = Mp3StreamResolver::new(KEY, &manifest).unwrap();
        for byte in &reference {
            resolver.push(&[*byte]).unwrap();
        }
        same(
            resolver.finish(StreamEnd::Complete),
            mp3::resolve(&audio, KEY, &manifest),
        );
    }
}

#[test]
fn mp3_late_duplicates_missing_order_and_overlaps_match_batch() {
    let reference = frames(0..100, 0);
    let audio = mp3::Mp3Audio::from_bytes(&reference).unwrap();
    let mut manifest = mp3::mark_frames(&audio, KEY, 20, 40).unwrap();
    for range in [12..20, 40..48] {
        let mut bytes = reference.clone();
        bytes.extend(frames(range, 0));
        same(
            stream_mp3(&bytes, &manifest, 99),
            mp3::resolve(&mp3::Mp3Audio::from_bytes(&bytes).unwrap(), KEY, &manifest),
        );
    }
    for bytes in [frames(0..47, 0), frames((40..48).chain(12..20), 0)] {
        same(
            stream_mp3(&bytes, &manifest, 99),
            mp3::resolve(&mp3::Mp3Audio::from_bytes(&bytes).unwrap(), KEY, &manifest),
        );
    }
    manifest
        .segments
        .extend(mp3::mark_frames(&audio, KEY, 60, 80).unwrap().segments);
    manifest.segments.reverse();
    same(
        stream_mp3(&reference, &manifest, 99),
        mp3::resolve(&audio, KEY, &manifest),
    );
    manifest
        .segments
        .extend(mp3::mark_frames(&audio, KEY, 30, 70).unwrap().segments);
    assert!(matches!(
        stream_mp3(&reference, &manifest, 99),
        Err(Error::OverlappingSegments)
    ));
}

#[test]
fn observers_emit_serializable_exact_windows_and_can_cancel_irreversibly() {
    let samples = common::samples(1000, 2000);
    let mut resolver = PcmStreamResolver::new("demo", &common::fixture()).unwrap();
    let mut records = vec![];
    let progress = resolver
        .push_with(&samples, &mut |event| {
            if let StreamEvent::Fingerprint(record) = event {
                records.push(record);
            }
            ControlFlow::Continue(())
        })
        .unwrap();
    let pcm_bytes: Vec<_> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    assert_eq!(records.len() as u64, progress.windows_hashed);
    for (index, record) in records.into_iter().enumerate() {
        assert_eq!(record.clock, ExactClock::Pcm8kSamples);
        assert_eq!(record.offset, (index * 80) as u64);
        assert_eq!(
            record.digest,
            <[u8; 32]>::from(Sha256::digest(&pcm_bytes[index * 160..index * 160 + 16000]))
        );
        let serialized = serde_json::to_vec(&record).unwrap();
        assert_eq!(
            serde_json::from_slice::<Fingerprint>(&serialized).unwrap(),
            record
        );
    }
    resolver.finish(StreamEnd::Complete).unwrap();

    let bytes = frames(0..40, 0);
    let audio = mp3::Mp3Audio::from_bytes(&bytes).unwrap();
    let mut resolver = Mp3StreamResolver::new(KEY, &empty_mp3()).unwrap();
    let mut records = vec![];
    resolver
        .push_with(&bytes, &mut |event| {
            if let StreamEvent::Fingerprint(record) = event {
                records.push(record);
            }
            ControlFlow::Continue(())
        })
        .unwrap();
    assert_eq!(records.len(), 33);
    for (index, record) in records.iter().enumerate() {
        assert_eq!(record.offset, index as u64);
        assert_eq!(record.clock, ExactClock::Mp3Frames);
        assert_eq!(
            record
                .digest
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>(),
            audio.boundary_anchor(index).unwrap()
        );
    }
    assert!(
        resolver
            .finish(StreamEnd::Complete)
            .unwrap()
            .segments
            .is_empty()
    );

    let mut pcm = PcmStreamResolver::new("demo", &common::fixture()).unwrap();
    assert!(
        pcm.push_with(&samples, &mut |_| ControlFlow::Break(()))
            .is_err()
    );
    assert!(pcm.push(&[]).is_err());
    assert!(pcm.finish(StreamEnd::Complete).is_err());
    let mut mp3 = Mp3StreamResolver::new(KEY, &empty_mp3()).unwrap();
    assert!(
        mp3.push_with(&bytes, &mut |_| ControlFlow::Break(()))
            .is_err()
    );
    assert!(mp3.push(&[]).is_err());
    assert!(mp3.finish(StreamEnd::Complete).is_err());
    let mut pcm = PcmStreamResolver::new("demo", &common::fixture()).unwrap();
    assert!(pcm.push_with(&[], &mut |_| ControlFlow::Break(())).is_err());
    assert!(pcm.finish(StreamEnd::Complete).is_err());
}

#[test]
fn explicit_incomplete_input_rejects_even_legal_boundaries() {
    let mut pcm = PcmStreamResolver::new("demo", &common::fixture()).unwrap();
    pcm.push(&common::samples(1000, 2000)).unwrap();
    assert!(pcm.finish(StreamEnd::Incomplete).is_err());
    let mut mp3 = Mp3StreamResolver::new(KEY, &empty_mp3()).unwrap();
    mp3.push(&frame(0, 0)).unwrap();
    assert!(mp3.finish(StreamEnd::Incomplete).is_err());
}

#[test]
fn expected_length_rejects_valid_boundary_truncation_and_excess() {
    let samples = common::samples(1000, 2000);
    let expected_bytes = (samples.len() as u64 + 1) * 2;
    let mut pcm = PcmStreamResolver::new("demo", &common::fixture())
        .unwrap()
        .with_expected_input_bytes(expected_bytes)
        .unwrap();
    pcm.push(&samples).unwrap();
    assert!(pcm.finish(StreamEnd::Complete).is_err());
    let mut pcm = PcmStreamResolver::new("demo", &common::fixture())
        .unwrap()
        .with_expected_input_bytes(expected_bytes)
        .unwrap();
    pcm.push(&samples).unwrap();
    pcm.push(&[7]).unwrap();
    pcm.finish(StreamEnd::Complete).unwrap();
    let mut pcm = PcmStreamResolver::new("demo", &common::fixture())
        .unwrap()
        .with_expected_input_bytes(2)
        .unwrap();
    assert!(pcm.push(&[1, 2]).is_err());
    assert!(pcm.finish(StreamEnd::Complete).is_err());
    assert!(
        PcmStreamResolver::new("demo", &common::fixture())
            .unwrap()
            .with_expected_input_bytes(3)
            .is_err()
    );

    let bytes = frames(0..60, 0);
    let expected_bytes = bytes.len() as u64 + frame(60, 0).len() as u64;
    let manifest =
        mp3::mark_frames(&mp3::Mp3Audio::from_bytes(&bytes).unwrap(), KEY, 20, 40).unwrap();
    let mut mp3 = Mp3StreamResolver::new(KEY, &manifest)
        .unwrap()
        .with_expected_input_bytes(expected_bytes)
        .unwrap();
    mp3.push(&bytes).unwrap();
    assert!(mp3.finish(StreamEnd::Complete).is_err());
    let mut mp3 = Mp3StreamResolver::new(KEY, &manifest)
        .unwrap()
        .with_expected_input_bytes(bytes.len() as u64)
        .unwrap();
    mp3.push(&bytes).unwrap();
    mp3.finish(StreamEnd::Complete).unwrap();
    let mut mp3 = Mp3StreamResolver::new(KEY, &empty_mp3())
        .unwrap()
        .with_expected_input_bytes(4)
        .unwrap();
    assert!(mp3.push(&bytes).is_err());
    assert!(mp3.finish(StreamEnd::Complete).is_err());
    assert!(
        Mp3StreamResolver::new(KEY, &empty_mp3())
            .unwrap()
            .with_expected_input_bytes(mp3::MAX_MP3_BYTES as u64 + 1)
            .is_err()
    );
}

#[test]
fn malformed_mp3_and_every_truncated_frame_or_tag_preserve_parser_acceptance() {
    let tagged = [
        b"ID3\x04\0\x10\0\0\0\x04junk3DI\x04\0\x10\0\0\0\x04".as_slice(),
        &frame(0, 0),
        b"TAG",
        &[0; 125],
    ]
    .concat();
    for end in 0..=tagged.len() {
        assert_eq!(
            stream_mp3(&tagged[..end], &empty_mp3(), 17).is_ok(),
            mp3::Mp3Audio::from_bytes(&tagged[..end]).is_ok(),
            "prefix {end}"
        );
    }
    for tag in [
        b"ID3\x01\0\0\0\0\0\0".as_slice(),
        b"ID3\x03\xff\0\0\0\0\0",
        b"ID3\x03\0\x01\0\0\0\0",
        b"ID3\x03\0\0\x80\0\0\0",
        b"ID3\x04\0\x10\0\0\0\0bad\x04\0\x10\0\0\0\0",
        b"ID3\x04\0\0\x08\0\0\0",
        b"APETAGEX",
    ] {
        let bytes = [tag, &frame(0, 0)].concat();
        assert!(stream_mp3(&bytes, &empty_mp3(), 1).is_err());
        assert!(mp3::Mp3Audio::from_bytes(&bytes).is_err());
    }
    let mut seed = 0x5eed_1234;
    for length in (0..4096).step_by(7) {
        let mut bytes: Vec<_> = (0..length).map(|_| next(&mut seed) as u8).collect();
        if length > 4 {
            bytes[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0]);
        }
        assert_eq!(
            stream_mp3(&bytes, &empty_mp3(), 7).is_ok(),
            mp3::Mp3Audio::from_bytes(&bytes).is_ok()
        );
    }
}

#[test]
fn trailing_tag_detection_matches_batch_even_inside_frame_payload_or_leading_tag() {
    let mut inside_frame = frame(2, 0);
    let start = inside_frame.len() - 128;
    inside_frame[start..start + 3].copy_from_slice(b"TAG");
    let mut inside_previous_frame = frames([0, 0], 1);
    let start = inside_previous_frame.len() - 128;
    inside_previous_frame[start..start + 3].copy_from_slice(b"TAG");
    let mut inside_tag = tag_header(64).to_vec();
    inside_tag.extend([0; 64]);
    inside_tag.extend(frame(0, 1));
    let start = inside_tag.len() - 128;
    inside_tag[start..start + 3].copy_from_slice(b"TAG");
    for bytes in [inside_frame, inside_previous_frame, inside_tag] {
        assert!(mp3::Mp3Audio::from_bytes(&bytes).is_err());
        for seed in 1..20 {
            assert!(stream_mp3(&bytes, &empty_mp3(), seed).is_err());
        }
        let mut resolver = Mp3StreamResolver::new(KEY, &empty_mp3()).unwrap();
        for byte in bytes {
            resolver.push(&[byte]).unwrap();
        }
        assert!(resolver.finish(StreamEnd::Complete).is_err());
    }
}

#[test]
fn unsupported_headers_seek_markers_and_trailer_suffixes_fail_and_poison() {
    let base = frame(0, 0);
    let mut cases = vec![];
    for (position, values) in [
        (0, vec![0, 0xfe]),
        (1, vec![0xe3, 0xf3, 0xfd, 0xff]),
        (2, vec![0, 0xf0, 0x9c]),
        (3, vec![2]),
    ] {
        for value in values {
            let mut bytes = base.clone();
            bytes[position] = value;
            cases.push(bytes);
        }
    }
    let mut changed_rate = base.clone();
    changed_rate.extend(frame(0, 1));
    cases.push(changed_rate);
    for crc in [false, true] {
        for mono in [false, true] {
            for marker in [b"Xing", b"Info", b"VBRI"] {
                for crc_offset in [0, usize::from(crc) * 2] {
                    let mut bytes = base.clone();
                    bytes[1] = if crc { 0xfa } else { 0xfb };
                    bytes[3] = if mono { 0xc0 } else { 0 };
                    let offset = if marker == b"VBRI" {
                        36
                    } else {
                        4 + if mono { 17 } else { 32 }
                    } + crc_offset;
                    bytes[offset..offset + 4].copy_from_slice(marker);
                    cases.push(bytes);
                }
            }
        }
    }
    for trailing in [b"TAG".as_slice(), b"ID3", b"\0", &[0xff; 3]] {
        cases.push([base.as_slice(), trailing].concat());
    }
    cases.push([base.as_slice(), b"TAG", &[0; 125], b"x"].concat());
    for bytes in cases {
        assert!(mp3::Mp3Audio::from_bytes(&bytes).is_err());
        assert!(stream_mp3(&bytes, &empty_mp3(), 17).is_err());
        let mut resolver = Mp3StreamResolver::new(KEY, &empty_mp3()).unwrap();
        if resolver.push(&bytes).is_err() {
            assert!(resolver.push(&base).is_err());
            assert!(resolver.finish(StreamEnd::Complete).is_err());
        }
    }
}

fn tag_header(size: usize) -> [u8; 10] {
    let mut header = *b"ID3\x04\0\0\0\0\0\0";
    for index in 0..4 {
        header[9 - index] = ((size >> (7 * index)) & 127) as u8;
    }
    header
}

#[test]
fn metadata_is_skipped_with_bounded_memory_and_combined_limit() {
    let size = mp3::MAX_METADATA_BYTES - 10 - 128;
    let mut resolver = Mp3StreamResolver::new(KEY, &empty_mp3()).unwrap();
    resolver.push(&tag_header(size)).unwrap();
    let block = [7; 8192];
    let mut remaining = size;
    while remaining > 0 {
        let count = remaining.min(block.len());
        assert!(resolver.push(&block[..count]).unwrap().buffered_audio_bytes <= 128);
        remaining -= count;
    }
    resolver.push(&frame(0, 0)).unwrap();
    resolver
        .push(&[b"TAG".as_slice(), &[0; 125]].concat())
        .unwrap();
    resolver.finish(StreamEnd::Complete).unwrap();
    let mut resolver = Mp3StreamResolver::new(KEY, &empty_mp3()).unwrap();
    assert!(resolver.push(&tag_header(mp3::MAX_METADATA_BYTES)).is_err());
    assert!(resolver.finish(StreamEnd::Complete).is_err());
}

#[test]
fn constructors_preserve_manifest_algorithm_version_and_identity_checks() {
    assert!(PcmStreamResolver::new("other", &common::fixture()).is_err());
    assert!(Mp3StreamResolver::new(KEY, &common::fixture()).is_err());
    let bytes = frames(0..60, 0);
    let manifest =
        mp3::mark_frames(&mp3::Mp3Audio::from_bytes(&bytes).unwrap(), KEY, 20, 40).unwrap();
    assert!(PcmStreamResolver::new(KEY, &manifest).is_err());
    let mut invalid = common::fixture();
    invalid.segments[0].before.make_ascii_uppercase();
    assert!(PcmStreamResolver::new("demo", &invalid).is_err());
    let mut invalid = common::fixture();
    invalid.segments = vec![invalid.segments[0].clone(); 1025];
    assert!(PcmStreamResolver::new("demo", &invalid).is_err());
    let mut invalid = manifest;
    invalid.version = 0;
    assert!(Mp3StreamResolver::new(KEY, &invalid).is_err());
    let empty_pcm = Manifest {
        version: 0,
        episode_key: "demo".into(),
        segments: vec![],
    };
    assert!(
        PcmStreamResolver::new("demo", &empty_pcm)
            .unwrap()
            .finish(StreamEnd::Complete)
            .unwrap()
            .segments
            .is_empty()
    );
}

#[test]
fn extended_duration_retains_constant_audio_and_finds_late_anchors() {
    let samples: Vec<_> = [common::anchor(1), vec![0; 8000], common::anchor(2)].concat();
    let manifest = mark(&PcmAudio::from_samples(&samples), "demo", 1000, 2000).unwrap();
    let mut pcm = PcmStreamResolver::new("demo", &manifest).unwrap();
    pcm.push(&common::anchor(1)).unwrap();
    for _ in 0..120 {
        let progress = pcm.push(&[0; 8000]).unwrap();
        assert_eq!(progress.buffered_audio_bytes, 16000);
    }
    pcm.push(&common::anchor(2)).unwrap();
    let resolved = pcm.finish(StreamEnd::Complete).unwrap();
    assert_eq!(
        (resolved.segments[0].start_ms, resolved.segments[0].end_ms),
        (1000, 121000)
    );

    let reference = mp3::Mp3Audio::from_bytes(&frames(0..60, 0)).unwrap();
    let manifest = mp3::mark_frames(&reference, KEY, 20, 40).unwrap();
    let mut resolver = Mp3StreamResolver::new(KEY, &manifest).unwrap();
    resolver.push(&frames(0..32, 0)).unwrap();
    let filler: Vec<_> = (0..100).flat_map(|_| frame(200, 0)).collect();
    for _ in 0..350 {
        let progress = resolver.push(&filler).unwrap();
        assert!(progress.buffered_audio_bytes <= 9 * 1441 + 128);
    }
    resolver.push(&frames(40..48, 0)).unwrap();
    let result = resolver.finish(StreamEnd::Complete).unwrap();
    assert_eq!(
        result.segments[0].end_ms,
        (35032_u64 * 1152 * 1000 / 44100) as u32
    );
}

/// Full window hashing and matching, generated in fixed blocks; no audio files.
#[test]
#[ignore = "multi-hour CPU benchmark; run release --ignored --nocapture"]
fn multi_hour_streaming_benchmark() {
    let hours: u64 =
        std::env::var("SOUNDSKIP_STREAM_BENCH_HOURS").map_or(4, |v| v.parse().unwrap());
    assert!((2..=8).contains(&hours));
    let duration_seconds = hours * 3600;
    let samples: Vec<_> = [common::anchor(1), vec![0; 8000], common::anchor(2)].concat();
    let manifest = mark_pcm_v1(&PcmAudio::from_samples(&samples), KEY, 1000, 2000).unwrap();
    let start = Instant::now();
    let mut pcm = PcmStreamResolver::new(KEY, &manifest).unwrap();
    pcm.push(&common::anchor(1)).unwrap();
    for _ in 0..duration_seconds - 2 {
        assert_eq!(pcm.push(&[0; 8000]).unwrap().buffered_audio_bytes, 16000);
    }
    let progress = pcm.push(&common::anchor(2)).unwrap();
    let result = pcm.finish(StreamEnd::Complete).unwrap();
    assert_eq!(
        result.segments[0].end_ms,
        ((duration_seconds - 1) * 1000) as u32
    );
    assert_eq!(progress.windows_hashed, duration_seconds * 100 - 99);
    eprintln!(
        "PCM {hours}h: {:?}, {} input bytes, {} exact SHA-256 windows, <=16000 buffered audio bytes",
        start.elapsed(),
        progress.input_bytes,
        progress.windows_hashed
    );

    let reference = mp3::Mp3Audio::from_bytes(&frames(0..60, 0)).unwrap();
    let manifest = mp3::mark_frames(&reference, KEY, 20, 40).unwrap();
    let total_frames = duration_seconds * 44100 / 1152;
    let filler_frame = frame(202, 0); // 128 kbps, no padding
    let filler: Vec<_> = (0..100)
        .flat_map(|_| filler_frame.iter().copied())
        .collect();
    let start = Instant::now();
    let mut resolver = Mp3StreamResolver::new(KEY, &manifest).unwrap();
    resolver.push(&frames(0..32, 0)).unwrap();
    let mut remaining = total_frames - 40;
    while remaining >= 100 {
        assert!(resolver.push(&filler).unwrap().buffered_audio_bytes <= 9 * 1441 + 128);
        remaining -= 100;
    }
    for _ in 0..remaining {
        resolver.push(&filler_frame).unwrap();
    }
    let progress = resolver.push(&frames(40..48, 0)).unwrap();
    let result = resolver.finish(StreamEnd::Complete).unwrap();
    assert_eq!(
        result.segments[0].end_ms,
        ((total_frames - 8) * 1152 * 1000 / 44100) as u32
    );
    assert_eq!(progress.windows_hashed, total_frames - 7);
    assert!(progress.input_bytes <= mp3::MAX_MP3_BYTES as u64);
    eprintln!(
        "MP3 {hours}h: {:?}, {} input bytes, {} exact SHA-256 windows, <=13097 allocated audio/tail payload bytes",
        start.elapsed(),
        progress.input_bytes,
        progress.windows_hashed
    );
}
