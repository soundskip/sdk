use soundskip_mobile::*;

fn key() -> String {
    episode_key(
        podcast_key(PodcastIdentityKind::Guid, "podcast".into()).unwrap(),
        "episode".into(),
    )
    .unwrap()
}

fn samples() -> Vec<i16> {
    let mut state = 1_u32;
    (0..40_000)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((state >> 16) as i32 - 32_768) as i16
        })
        .collect()
}

fn request() -> MarkRequest {
    MarkRequest {
        episode_key: key(),
        start_ms: 1500,
        end_ms: 2500,
    }
}

fn mp3_bytes() -> Vec<u8> {
    (0..80_u8)
        .flat_map(|index| {
            let mut frame = vec![0xff, 0xfb, 0x90, 0];
            frame.extend((4..417).map(|offset| (index as usize * 31 + offset * 7) as u8));
            frame
        })
        .collect()
}

#[test]
fn exact_identity_and_validation() {
    let podcast = podcast_key(
        PodcastIdentityKind::Guid,
        "550e8400-e29b-41d4-a716-446655440000".into(),
    )
    .unwrap();
    assert_eq!(
        podcast,
        "afb1442c28eb9c47bf841d58529be175f189b075c691b84b60325fb9e63839b4"
    );
    assert_eq!(
        episode_key(podcast, "ep-1".into()).unwrap(),
        "0d8bc7f01150e89917e8e0e4de6cc4b425cf8780e0aa27a6866a5d8eeee0ca56"
    );
    assert!(matches!(
        podcast_key(PodcastIdentityKind::Feed, "".into()),
        Err(MobileError::InvalidInput { .. })
    ));
}

#[test]
fn pcm_verified_roundtrip_and_shift() {
    let data = samples();
    let reference = PcmAudio::from_samples(data.clone());
    let marked = reference.mark_verified(request()).unwrap();
    let parsed = Annotation::from_json(marked.to_json().unwrap()).unwrap();
    assert_eq!(parsed.episode_key(), key());
    let mut shifted = vec![42; 3200];
    shifted.extend(data);
    let result = PcmAudio::from_samples(shifted)
        .resolve(key(), parsed)
        .unwrap();
    assert_eq!(result.clock, Clock::Pcm8Khz);
    assert_eq!(result.evidence, Evidence::ExactWholeRenditionUniqueAnchors);
    assert_eq!(
        (result.intervals[0].start_ms, result.intervals[0].end_ms),
        (1900, 2900)
    );
}

#[test]
fn absent_insertion_and_empty_annotations_return_no_candidates() {
    let data = samples();
    let annotation = PcmAudio::from_samples(data.clone())
        .mark_verified(request())
        .unwrap();
    let removed = [&data[..12_000], &data[20_000..]].concat();
    assert!(
        PcmAudio::from_samples(removed)
            .resolve(key(), annotation)
            .unwrap()
            .intervals
            .is_empty()
    );
    let empty = Annotation::from_json(format!(
        r#"{{"version":1,"episodeKey":"{}","segments":[]}}"#,
        key()
    ))
    .unwrap();
    assert!(
        PcmAudio::from_samples(data)
            .resolve(key(), empty)
            .unwrap()
            .intervals
            .is_empty()
    );
}

#[test]
fn pcm_mark_verifies_global_uniqueness_and_resolve_fails_closed() {
    let data = samples();
    let reference = PcmAudio::from_samples(data.repeat(2));
    assert!(matches!(
        reference.mark_verified(request()),
        Err(MobileError::AmbiguousAnchor {
            segment: 0,
            side: AnchorSide::Before
        })
    ));
    let annotation = PcmAudio::from_samples(data)
        .mark_verified(request())
        .unwrap();
    assert!(matches!(
        PcmAudio::from_samples(vec![0; 40_000]).resolve(key(), annotation.clone()),
        Err(MobileError::MissingAnchor {
            segment: 0,
            side: AnchorSide::Before
        })
    ));
    assert!(matches!(
        reference.resolve("a".repeat(64), annotation),
        Err(MobileError::EpisodeMismatch)
    ));
}

#[test]
fn mp3_bytes_file_boundary_and_repeated_anchor() {
    let bytes = mp3_bytes();
    let audio = Mp3Audio::from_bytes(bytes.clone()).unwrap();
    assert_eq!(audio.frame_count(), 80);
    assert_eq!(audio.sample_rate(), 44_100);
    let annotation = audio
        .mark_verified(MarkRequest {
            episode_key: key(),
            start_ms: audio.boundary_ms(8).unwrap(),
            end_ms: audio.boundary_ms(20).unwrap(),
        })
        .unwrap();
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), &bytes).unwrap();
    let result = Mp3Audio::from_path(file.path().to_str().unwrap().into())
        .unwrap()
        .resolve(key(), annotation.clone())
        .unwrap();
    assert_eq!(result.clock, Clock::EncodedMp3Frames);
    let session = LocalPlayback::new(default_playback_options()).unwrap();
    let file_path = file.path().to_str().unwrap().to_string();
    let json = annotation.to_json().unwrap();
    assert!(matches!(
        session.resolve_file(file_path.clone(), key(), json.clone(), None),
        Err(MobileError::UnverifiedCompletion)
    ));
    let mut options = default_playback_options();
    options.completeness = InputCompleteness::CallerVerifiedComplete;
    let progressive = LocalPlayback::new(options)
        .unwrap()
        .resolve_file(file_path, key(), json, None)
        .unwrap();
    assert_eq!(progressive.exact.clock, Clock::EncodedMp3Frames);
    assert!(progressive.decode.is_none());
    assert_eq!(progressive.exact.intervals, result.intervals);
    assert_eq!(
        (result.intervals[0].start_ms, result.intervals[0].end_ms),
        (208, 522)
    );
    assert_eq!(
        rendition_id(file.path().to_str().unwrap().into())
            .unwrap()
            .len(),
        64
    );
    assert!(matches!(
        Mp3Audio::from_bytes(bytes.repeat(2))
            .unwrap()
            .resolve(key(), annotation),
        Err(MobileError::AmbiguousAnchor { .. })
    ));
    assert!(
        audio
            .mark_verified(MarkRequest {
                episode_key: key(),
                start_ms: 209,
                end_ms: 522
            })
            .is_err()
    );
    assert!(Mp3Audio::from_bytes(vec![1, 2, 3]).is_err());
}

#[test]
fn strict_json_and_algorithm_separation() {
    for json in ["{}", "null", r#"{"version":1,"version":1}"#] {
        assert!(matches!(
            Annotation::from_json(json.into()),
            Err(MobileError::InvalidAnnotation { .. })
        ));
    }
    let v0 = r#"{"version":0,"episodeKey":"episode","segments":[]}"#;
    assert!(Annotation::from_json(v0.into()).is_err());
    let annotation = PcmAudio::from_samples(samples())
        .mark_verified(request())
        .unwrap();
    assert!(matches!(
        Mp3Audio::from_bytes(mp3_bytes())
            .unwrap()
            .resolve(key(), annotation),
        Err(MobileError::InvalidAnnotation { .. })
    ));
}

#[test]
fn wav_path_rejects_nonregular_or_missing() {
    let directory = tempfile::tempdir().unwrap();
    assert!(matches!(
        PcmAudio::from_wav(directory.path().to_str().unwrap().into()),
        Err(MobileError::InvalidAudio { .. })
    ));
    assert!(matches!(
        PcmAudio::from_wav(directory.path().join("missing").to_str().unwrap().into()),
        Err(MobileError::Io { .. })
    ));
}
