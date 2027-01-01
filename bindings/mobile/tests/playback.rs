use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use soundskip_mobile::*;

fn key() -> String {
    "a".repeat(64)
}

fn noise(seed: u64, count: usize) -> Vec<i16> {
    let mut state = seed;
    let mut smooth = 0.0;
    let mut previous = 0.0;
    (0..count)
        .map(|i| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let white = state as i32 as f64 / i32::MAX as f64;
            let t = i as f64 / 8000.0;
            let pole = 0.25 + 0.65 * (t * 1.73).sin().powi(2);
            smooth = pole * smooth + (1.0 - pole) * white;
            let high = white - previous;
            previous = white;
            ((0.55 * smooth + 0.2 * (t * 2.91).sin().powi(2) * high) * 18000.0) as i16
        })
        .collect()
}

fn wav(samples: &[i16]) -> tempfile::NamedTempFile {
    let file = tempfile::NamedTempFile::new().unwrap();
    let len = samples.len() as u32 * 2;
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((36 + len).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16_u32.to_le_bytes());
    bytes.extend(1_u16.to_le_bytes());
    bytes.extend(1_u16.to_le_bytes());
    bytes.extend(8000_u32.to_le_bytes());
    bytes.extend(16000_u32.to_le_bytes());
    bytes.extend(2_u16.to_le_bytes());
    bytes.extend(16_u16.to_le_bytes());
    bytes.extend(b"data");
    bytes.extend(len.to_le_bytes());
    for sample in samples {
        bytes.extend(sample.to_le_bytes());
    }
    std::fs::write(file.path(), bytes).unwrap();
    file
}

fn path(file: &tempfile::NamedTempFile) -> String {
    file.path().to_str().unwrap().into()
}
fn session() -> Arc<LocalPlayback> {
    LocalPlayback::new(default_playback_options()).unwrap()
}
fn request() -> MarkRequest {
    MarkRequest {
        episode_key: key(),
        start_ms: 4000,
        end_ms: 8000,
    }
}

struct Progress {
    samples: Arc<AtomicU64>,
    stop_decoded: bool,
    stop_exact: bool,
    cancel: Option<Arc<LocalPlayback>>,
}
impl PlaybackObserver for Progress {
    fn on_progress(&self, progress: PlaybackProgress) -> bool {
        match progress {
            PlaybackProgress::Decoded { output_samples, .. } => {
                self.samples.store(output_samples, Ordering::Relaxed);
                if let Some(session) = &self.cancel {
                    session.cancel();
                }
                !self.stop_decoded
            }
            PlaybackProgress::Exact { .. } => !self.stop_exact,
            _ => true,
        }
    }
}
fn observer(stop_decoded: bool, stop_exact: bool) -> Box<dyn PlaybackObserver> {
    Box::new(Progress {
        samples: Arc::default(),
        stop_decoded,
        stop_exact,
        cancel: None,
    })
}

#[test]
fn normalized_exact_file_roundtrip_identity_and_global_uniqueness() {
    let samples = noise(123, 96_000);
    let source = wav(&samples);
    let session = session();
    let json = session
        .mark_normalized_file(path(&source), request(), None)
        .unwrap();
    let expected = PcmAudio::from_samples(samples.clone())
        .mark_verified(request())
        .unwrap();
    assert_eq!(json, expected.to_json().unwrap());
    let count = Arc::new(AtomicU64::new(0));
    let progress = Progress {
        samples: count.clone(),
        stop_decoded: false,
        stop_exact: false,
        cancel: None,
    };
    let result = session
        .resolve_file(path(&source), key(), json.clone(), Some(Box::new(progress)))
        .unwrap();
    assert_eq!(result.exact.clock, Clock::DecodedPcm8Khz);
    assert_eq!(
        result.exact.evidence,
        Evidence::ExactWholeRenditionUniqueAnchors
    );
    assert_eq!(result.exact.intervals[0].start_ms, 4000);
    let summary = result.decode.unwrap();
    assert_eq!(summary.end, DecodeEnd::DeclaredDurationReached);
    assert_eq!(summary.output_samples, 96_000);
    assert_eq!(count.load(Ordering::Relaxed), 96_000);
    assert!(matches!(
        session.resolve_file(path(&source), "b".repeat(64), json.clone(), None),
        Err(MobileError::EpisodeMismatch)
    ));
    assert!(matches!(
        session.resolve_file(path(&source), "episode".into(), json.clone(), None),
        Err(MobileError::InvalidInput { .. })
    ));
    let repeated = wav(&samples.repeat(2));
    assert!(matches!(
        session.resolve_file(path(&repeated), key(), json, None),
        Err(MobileError::AmbiguousAnchor { .. })
    ));
    assert!(matches!(
        session.mark_normalized_file(path(&repeated), request(), None),
        Err(MobileError::AmbiguousAnchor { .. })
    ));
    assert!(matches!(
        session.resolve_file(path(&source), key(), "{}".into(), None),
        Err(MobileError::InvalidAnnotation { .. })
    ));
}

#[test]
fn cancellation_before_during_and_after_decode_is_final() {
    let source = wav(&noise(123, 96_000));
    let json = session()
        .mark_normalized_file(path(&source), request(), None)
        .unwrap();
    let cancelled = session();
    cancelled.cancel();
    assert!(matches!(
        cancelled.resolve_file("does-not-exist".into(), key(), json.clone(), None),
        Err(MobileError::Cancelled)
    ));
    for (decoded, exact) in [(true, false), (false, true)] {
        assert!(matches!(
            session().resolve_file(
                path(&source),
                key(),
                json.clone(),
                Some(observer(decoded, exact))
            ),
            Err(MobileError::Cancelled)
        ));
    }
    let session = session();
    let progress = Progress {
        samples: Arc::default(),
        stop_decoded: false,
        stop_exact: false,
        cancel: Some(session.clone()),
    };
    assert!(matches!(
        session.resolve_file(path(&source), key(), json, Some(Box::new(progress))),
        Err(MobileError::Cancelled)
    ));
    assert!(matches!(
        session.mark_acoustic_file(path(&source), 32019, 64043, true, None),
        Err(MobileError::Cancelled)
    ));
}

#[test]
fn conservative_local_acoustic_evidence_and_explicit_boundary_only_policy() {
    let mut samples = noise(123, 96_000);
    let source = wav(&samples);
    let session = session();
    assert!(default_acoustic_policy().require_known_inside);
    let document = session
        .mark_acoustic_file(path(&source), 32019, 64043, true, None)
        .unwrap();
    assert!(Annotation::from_json(document.clone()).is_err());
    let known = session
        .resolve_acoustic_file(
            path(&source),
            document.clone(),
            default_acoustic_policy(),
            None,
        )
        .unwrap();
    assert_eq!(known.clock, Clock::DecodedPcm8Khz);
    assert_eq!(known.gap, AcousticGapEvidence::KnownMarkedAudio);
    assert_eq!(known.interval.unwrap().start_sample, 32019);
    assert!(known.before.unique && known.after.unique);
    samples[32019..64043].copy_from_slice(&noise(567, 32024));
    let changed = wav(&samples);
    let unknown = session
        .resolve_acoustic_file(
            path(&changed),
            document.clone(),
            default_acoustic_policy(),
            None,
        )
        .unwrap();
    assert_eq!(unknown.gap, AcousticGapEvidence::Unknown);
    assert_eq!(unknown.withheld, Some(AcousticWithheld::UnknownGap));
    assert!(unknown.interval.is_none());
    let mut policy = default_acoustic_policy();
    policy.require_known_inside = false;
    let boundary_only = session
        .resolve_acoustic_file(path(&changed), document, policy, None)
        .unwrap();
    assert_eq!(boundary_only.gap, AcousticGapEvidence::Unknown);
    assert!(boundary_only.interval.is_some());
    let no_inside = session
        .mark_acoustic_file(path(&source), 32019, 64043, false, None)
        .unwrap();
    assert!(
        session
            .resolve_acoustic_file(
                path(&source),
                no_inside.clone(),
                default_acoustic_policy(),
                None
            )
            .unwrap()
            .interval
            .is_none()
    );
    let mut policy = default_acoustic_policy();
    policy.min_similarity = f64::NAN;
    assert!(matches!(
        session.resolve_acoustic_file(path(&source), no_inside, policy, None),
        Err(MobileError::InvalidAcoustic { .. })
    ));
    assert!(matches!(
        session.resolve_acoustic_file(path(&source), "{}".into(), default_acoustic_policy(), None),
        Err(MobileError::InvalidAcoustic { .. })
    ));
}

#[test]
fn budgets_and_truncated_input_withhold_results() {
    let source = wav(&noise(123, 96_000));
    let json = session()
        .mark_normalized_file(path(&source), request(), None)
        .unwrap();
    for bad in [0, 65537] {
        let mut options = default_playback_options();
        options.block_samples = bad;
        assert!(matches!(
            LocalPlayback::new(options),
            Err(MobileError::InvalidInput { .. })
        ));
    }
    let mut options = default_playback_options();
    options.max_output_samples = 64_000;
    assert!(
        LocalPlayback::new(options)
            .unwrap()
            .resolve_file(path(&source), key(), json.clone(), None)
            .is_err()
    );
    let mut options = default_playback_options();
    options.max_input_bytes = 1024;
    assert!(
        LocalPlayback::new(options)
            .unwrap()
            .resolve_file(path(&source), key(), json.clone(), None)
            .is_err()
    );
    source.as_file().set_len(180_000).unwrap();
    assert!(
        session()
            .resolve_file(path(&source), key(), json, None)
            .is_err()
    );
}
