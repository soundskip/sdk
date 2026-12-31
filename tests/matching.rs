mod common;

use common::{anchor, audio, fixture, samples};
use soundskip::{Error, Manifest, PcmAudio, mark, resolve};

fn assert_times(prefix_ms: usize, gap_ms: usize, expected: Option<(u32, u32)>) {
    let resolved = resolve(&audio(prefix_ms, gap_ms), "demo", &fixture()).unwrap();
    let times: Vec<_> = resolved
        .segments
        .iter()
        .map(|s| (s.start_ms, s.end_ms))
        .collect();
    assert_eq!(times, expected.into_iter().collect::<Vec<_>>());
}

#[test]
fn mark_matches_shared_fixture_and_roundtrips() {
    let manifest = mark(&audio(1_000, 2_000), "demo", 2_000, 4_000).unwrap();
    assert_eq!(manifest, fixture());
    assert_eq!(
        Manifest::from_json(&serde_json::to_string(&manifest).unwrap()).unwrap(),
        manifest
    );
}

#[test]
fn resolves_reference_earlier_and_later_offsets() {
    assert_times(1_000, 2_000, Some((2_000, 4_000)));
    assert_times(500, 2_000, Some((1_500, 3_500)));
    assert_times(1_700, 2_000, Some((2_700, 4_700)));
    assert_times(0, 2_000, Some((1_000, 3_000)));
}

#[test]
fn resolves_variable_and_empty_gaps_without_reference_duration() {
    for gap in [10, 700, 3_000] {
        assert_times(500, gap, Some((1_500, 1_500 + gap as u32)));
    }
    assert_times(500, 0, None);
}

#[test]
fn declines_missing_and_changed_anchors_without_fallback() {
    for (index, side) in [(8_000, "before"), (32_000, "after")] {
        let mut changed = samples(1_000, 2_000);
        changed[index] += 1;
        assert!(matches!(
            resolve(&PcmAudio::from_samples(&changed), "demo", &fixture()),
            Err(Error::MissingAnchor { segment: 0, side: actual }) if actual == side
        ));
    }
    assert!(matches!(
        resolve(&PcmAudio::from_samples(&[]), "demo", &fixture()),
        Err(Error::MissingAnchor { side: "before", .. })
    ));
    let mut truncated = samples(1_000, 2_000);
    truncated.pop();
    assert!(matches!(
        resolve(&PcmAudio::from_samples(&truncated), "demo", &fixture()),
        Err(Error::MissingAnchor { side: "after", .. })
    ));
}

#[test]
fn declines_each_repeated_anchor_even_when_one_pair_would_fit() {
    for (k, side) in [(1, "before"), (2, "after")] {
        let mut repeated = samples(1_000, 2_000);
        repeated.extend(anchor(k));
        assert!(matches!(
            resolve(&PcmAudio::from_samples(&repeated), "demo", &fixture()),
            Err(Error::AmbiguousAnchor { side: actual, .. }) if actual == side
        ));
    }
    let silence = PcmAudio::from_samples(&vec![0; 40_000]);
    let manifest = mark(&silence, "demo", 2_000, 4_000).unwrap();
    assert!(matches!(
        resolve(&silence, "demo", &manifest),
        Err(Error::AmbiguousAnchor { .. })
    ));
}

#[test]
fn searches_only_the_ten_millisecond_grid() {
    assert!(matches!(
        resolve(&audio(1_001, 2_000), "demo", &fixture()),
        Err(Error::MissingAnchor { .. })
    ));
    let mut off_grid_duplicate = samples(1_000, 2_000);
    off_grid_duplicate.push(123);
    off_grid_duplicate.extend(anchor(1));
    assert_eq!(
        resolve(
            &PcmAudio::from_samples(&off_grid_duplicate),
            "demo",
            &fixture()
        )
        .unwrap()
        .segments[0]
            .start_ms,
        2_000
    );
}

#[test]
fn declines_reversed_and_overlapping_anchor_windows() {
    let reversed: Vec<_> = anchor(2).into_iter().chain(anchor(1)).collect();
    assert!(matches!(
        resolve(&PcmAudio::from_samples(&reversed), "demo", &fixture()),
        Err(Error::AnchorOrder(0))
    ));

    let overlapping: Vec<i16> = (0_i64..12_000)
        .map(|i| ((i * i * 3 + 3_571 * i + 11) % 60_001 - 30_000) as i16)
        .collect();
    let reference: Vec<_> = overlapping[..8_000]
        .iter()
        .copied()
        .chain(vec![0; 8_000])
        .chain(overlapping[4_000..].iter().copied())
        .collect();
    let manifest = mark(&PcmAudio::from_samples(&reference), "demo", 1_000, 2_000).unwrap();
    assert!(matches!(
        resolve(&PcmAudio::from_samples(&overlapping), "demo", &manifest),
        Err(Error::AnchorOrder(0))
    ));
}

#[test]
fn resolves_multiple_segments_in_local_order_and_rejects_overlap() {
    let mut track = vec![123; 8_000];
    for k in 1..=4 {
        track.extend(anchor(k));
        if k < 4 {
            track.extend(vec![-456; 8_000]);
        }
    }
    let pcm = PcmAudio::from_samples(&track);
    let first = mark(&pcm, "demo", 2_000, 3_000).unwrap().segments.remove(0);
    let second = mark(&pcm, "demo", 6_000, 7_000).unwrap().segments.remove(0);
    let mut manifest = fixture();
    manifest.segments = vec![second, first.clone()];
    let resolved = resolve(&pcm, "demo", &manifest).unwrap();
    assert_eq!(
        resolved
            .segments
            .iter()
            .map(|s| (s.start_ms, s.end_ms))
            .collect::<Vec<_>>(),
        vec![(2_000, 3_000), (6_000, 7_000)]
    );

    let spanning = mark(&pcm, "demo", 2_000, 7_000).unwrap().segments.remove(0);
    manifest.segments = vec![first, spanning];
    assert!(matches!(
        resolve(&pcm, "demo", &manifest),
        Err(Error::OverlappingSegments)
    ));
}

#[test]
fn empty_local_segment_inside_positive_segment_is_omitted() {
    let reference: Vec<_> = [1, 2, 3, 6, 4, 5].into_iter().flat_map(anchor).collect();
    let reference = PcmAudio::from_samples(&reference);
    let mut manifest = mark(&reference, "demo", 1_000, 5_000).unwrap();
    manifest
        .segments
        .extend(mark(&reference, "demo", 3_000, 4_000).unwrap().segments);
    let listener: Vec<_> = [1, 2, 3, 4, 5].into_iter().flat_map(anchor).collect();

    let resolved = resolve(&PcmAudio::from_samples(&listener), "demo", &manifest).unwrap();
    assert_eq!(
        resolved
            .segments
            .iter()
            .map(|s| (s.category.as_str(), s.start_ms, s.end_ms))
            .collect::<Vec<_>>(),
        vec![("sponsor", 1_000, 4_000)]
    );
}

#[test]
fn touching_local_segments_are_allowed() {
    let mut track = vec![123; 8_000];
    track.extend(anchor(1));
    track.extend(anchor(3));
    track.extend(anchor(4));
    track.extend(anchor(2));
    let pcm = PcmAudio::from_samples(&track);
    let mut manifest = mark(&pcm, "demo", 2_000, 3_000).unwrap();
    manifest
        .segments
        .extend(mark(&pcm, "demo", 3_000, 4_000).unwrap().segments);
    let resolved = resolve(&pcm, "demo", &manifest).unwrap();
    assert_eq!(resolved.segments.len(), 2);
    assert_eq!(resolved.segments[0].end_ms, resolved.segments[1].start_ms);
}

#[test]
fn empty_manifests_resolve_but_wrong_episodes_do_not() {
    let mut manifest = fixture();
    manifest.segments.clear();
    assert!(
        resolve(&PcmAudio::from_samples(&[]), "demo", &manifest)
            .unwrap()
            .segments
            .is_empty()
    );
    assert!(matches!(
        resolve(&audio(1_000, 2_000), "other", &manifest),
        Err(Error::EpisodeMismatch)
    ));
}

#[test]
fn mark_checks_boundaries_and_anchor_availability() {
    for (start, end) in [
        (0, 2_000),
        (990, 2_000),
        (2_001, 4_000),
        (2_000, 4_001),
        (2_000, 2_000),
        (4_000, 2_000),
        (1_000, 86_400_010),
    ] {
        assert!(mark(&audio(1_000, 2_000), "demo", start, end).is_err());
    }
    assert!(mark(&audio(1_000, 2_000), "demo", 2_000, 4_010).is_err());
    assert!(mark(&audio(1_000, 2_000), "Demo", 2_000, 4_000).is_err());
    assert!(mark(&PcmAudio::from_samples(&[]), "demo", 1_000, 2_000).is_err());
}
