use soundskip::{
    acoustic::{self, FingerprintChunk, Fingerprinter},
    variants::{
        BreakProfile, CommunityLabel, Label, Level, MAX_BREAKS, MAX_LABELS_PER_BREAK,
        MAX_RECORDING_SAMPLES, MAX_REFERENCES, Profile, Reason, Reference, ReferenceMarker,
    },
};

const START: usize = 32_000;
const END: usize = 64_000;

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

fn labels(entries: &[(&str, Label)]) -> Vec<CommunityLabel> {
    entries
        .iter()
        .map(|(source, label)| CommunityLabel {
            source_id: (*source).into(),
            label: *label,
        })
        .collect()
}

fn support() -> Vec<CommunityLabel> {
    labels(&[("label-b", Label::Sponsor), ("label-c", Label::Sponsor)])
}

fn reference(audio: &[i16]) -> Reference {
    Reference::from_samples("source-a", "fill-a", audio, START as u64, END as u64).unwrap()
}

fn profile(audio: &[i16], labels: Vec<CommunityLabel>) -> Profile {
    Profile::new(vec![
        BreakProfile::new("break-a", vec![reference(audio)], labels).unwrap(),
    ])
    .unwrap()
}

#[test]
fn independent_alternative_fills_resolve_the_same_logical_break() {
    let first = noise(123, 96_000);
    let mut second = first.clone();
    second[START..END].copy_from_slice(&noise(456, END - START));
    let refs = vec![
        reference(&first),
        Reference::from_samples("source-d", "fill-d", &second, START as u64, END as u64).unwrap(),
    ];
    let profile =
        Profile::new(vec![BreakProfile::new("break-a", refs, support()).unwrap()]).unwrap();
    for (audio, expected) in [(&first, "fill-a"), (&second, "fill-d")] {
        let out = profile.verify(audio).unwrap();
        let decision = &out.decisions[0];
        assert_eq!(decision.level, Level::StrongCandidate, "{decision:?}");
        let candidate = decision.candidate.as_ref().unwrap();
        assert_eq!(candidate.matched_variant_ids, [expected]);
        assert_eq!(candidate.interval.start_sample, START as u64);
        assert_eq!(candidate.interval.end_sample, END as u64);
        assert_eq!(decision.local.len(), 2);
        assert_eq!(decision.community.independent_sponsor_sources, 2);
    }
}

#[test]
fn alternative_fill_can_have_a_different_duration() {
    let first = noise(123, 96_000);
    let mut shorter = first[..START].to_vec();
    shorter.extend(noise(888, 24_000));
    shorter.extend_from_slice(&first[END..]);
    let profile = Profile::new(vec![
        BreakProfile::new(
            "break-a",
            vec![
                reference(&first),
                Reference::from_samples("source-d", "fill-d", &shorter, START as u64, 56_000)
                    .unwrap(),
            ],
            support(),
        )
        .unwrap(),
    ])
    .unwrap();
    let out = profile.verify(&shorter).unwrap();
    let d = &out.decisions[0];
    assert_eq!(d.level, Level::StrongCandidate, "{d:?}");
    let candidate = d.candidate.as_ref().unwrap();
    assert_eq!(candidate.matched_variant_ids, ["fill-d"]);
    assert_eq!(candidate.interval.end_sample, 56_000);
}

#[test]
fn duplicate_sources_and_reference_linked_labels_do_not_raise_confidence() {
    let source = noise(123, 96_000);
    let mut votes = labels(&[("source-a", Label::Sponsor), ("label-b", Label::Sponsor)]);
    votes.extend(labels(&[
        ("label-b", Label::Sponsor),
        ("label-b", Label::Sponsor),
    ]));
    let r = reference(&source);
    let alias = Reference::from_samples(
        "source-a",
        "renamed-fill",
        &source,
        START as u64,
        END as u64,
    )
    .unwrap();
    let profile = Profile::new(vec![
        BreakProfile::new("break-a", vec![r.clone(), r, alias], votes).unwrap(),
    ])
    .unwrap();
    let out = profile.verify(&source).unwrap();
    let d = &out.decisions[0];
    assert_eq!(d.level, Level::ReviewOnly);
    assert_eq!(d.local.len(), 1);
    assert_eq!(d.community.independent_sponsor_sources, 1);
    assert_eq!(d.community.reference_linked_sponsor_sources, 1);
    assert_eq!(d.community.duplicate_labels, 2);
    assert!(d.reasons.contains(&Reason::InsufficientIndependentLabels));
}

#[test]
fn distinct_edge_windows_are_not_deduplicated_by_the_baseline_document() {
    let source = noise(123, 96_000);
    let mut changed = source.clone();
    changed[32_032..32_064].copy_from_slice(&noise(456, 32));
    let refs = [(&source, "a"), (&changed, "b")]
        .into_iter()
        .map(|(samples, id)| {
            Reference::from_samples("source-a", id, samples, 32_032, 64_032).unwrap()
        })
        .collect();
    let profile =
        Profile::new(vec![BreakProfile::new("break-a", refs, support()).unwrap()]).unwrap();
    assert_eq!(profile.verify(&source).unwrap().decisions[0].local.len(), 2);
}

#[test]
fn editorial_disagreement_and_source_conflicts_withhold() {
    let source = noise(123, 96_000);
    for extra in [
        ("editorial-d", Label::Editorial),
        ("label-b", Label::Editorial),
        ("label-b", Label::Abstain),
    ] {
        let mut votes = support();
        votes.extend(labels(&[extra]));
        let out = profile(&source, votes).verify(&source).unwrap();
        let d = &out.decisions[0];
        assert_eq!(d.level, Level::Withhold);
        assert!(d.candidate.is_none());
        assert!(d.reasons.contains(&Reason::CommunityDisagreement));
        assert!(d.local[0].acoustic.interval.is_some());
    }
}

#[test]
fn abstentions_are_explicit_and_never_count_as_support() {
    let source = noise(123, 96_000);
    let out = profile(&source, labels(&[("label-b", Label::Abstain)]))
        .verify(&source)
        .unwrap();
    let d = &out.decisions[0];
    assert_eq!(d.level, Level::ReviewOnly);
    assert_eq!(d.community.abstaining_sources, 1);
    assert_eq!(d.community.independent_sponsor_sources, 0);
    assert!(d.candidate.is_some());
}

#[test]
fn unknown_fill_and_short_editorial_replacement_never_become_candidates() {
    let source = noise(123, 96_000);
    let profile = profile(&source, support());
    let mut full = source.clone();
    full[START..END].copy_from_slice(&noise(54321, END - START));
    let mut short = source.clone();
    short[40_000..44_000].copy_from_slice(&noise(777, 4_000));
    for listener in [full, short, noise(999, 96_000)] {
        let out = profile.verify(&listener).unwrap();
        let d = &out.decisions[0];
        assert_eq!(d.level, Level::Withhold, "{d:?}");
        assert!(d.candidate.is_none());
        assert!(d.reasons.contains(&Reason::NoCompleteKnownVariant));
    }
}

#[test]
fn brief_editorial_islands_never_produce_even_review_candidates() {
    for seed in [123, 54_321] {
        let source = noise(seed, 96_000);
        for votes in [support(), vec![]] {
            let profile = profile(&source, votes);
            for width in [80, 160, 320, 3_200] {
                for offset in [0, 1, 31, 63, 512, 8_021, 16_000, END - START - width] {
                    let mut listener = source.clone();
                    let start = START + offset;
                    listener[start..start + width].copy_from_slice(&noise(seed + 777, width));
                    let out = profile.verify(&listener).unwrap();
                    assert!(
                        out.decisions[0].candidate.is_none(),
                        "seed={seed} width={width} offset={offset}: {out:?}"
                    );
                    assert_eq!(out.decisions[0].level, Level::Withhold);
                }
            }
        }
    }
}

#[test]
fn sparse_changes_with_novel_seeds_and_mark_lengths_withhold_raw_intervals() {
    for (seed, length) in [(73_001, 24_000), (98_317, 48_000)] {
        let end = START + length;
        let source = noise(seed, end + 32_000);
        let reference =
            Reference::from_samples("source-a", "fill-a", &source, START as u64, end as u64)
                .unwrap();
        for votes in [support(), vec![]] {
            let profile = Profile::new(vec![
                BreakProfile::new("break-a", vec![reference.clone()], votes).unwrap(),
            ])
            .unwrap();
            assert!(
                profile.verify(&source).unwrap().decisions[0]
                    .candidate
                    .is_some()
            );
            for width in [40, 80, 800] {
                for offset in [0, length / 3 + 17, length / 2, length - width] {
                    let mut listener = source.clone();
                    let start = START + offset;
                    listener[start..start + width].copy_from_slice(&noise(seed + 127, width));
                    let out = profile.verify(&listener).unwrap();
                    let decision = &out.decisions[0];
                    assert_eq!(
                        decision.level,
                        Level::Withhold,
                        "seed={seed} length={length} width={width} offset={offset}: {out:?}"
                    );
                    assert!(decision.candidate.is_none());
                    assert!(
                        decision
                            .local
                            .iter()
                            .all(|local| local.acoustic.interval.is_none())
                    );
                }
            }
        }
    }
}

#[test]
fn removed_shortened_and_extended_unknown_fills_are_withheld() {
    let source = noise(123, 96_000);
    let profile = profile(&source, support());
    for replacement in [vec![], noise(333, 16_000), noise(444, 40_000)] {
        let mut listener = source[..START].to_vec();
        listener.extend(replacement);
        listener.extend_from_slice(&source[END..]);
        let out = profile.verify(&listener).unwrap();
        assert_eq!(out.decisions[0].level, Level::Withhold, "{out:?}");
        assert!(out.decisions[0].candidate.is_none());
    }
}

#[test]
fn whole_recording_repetitions_invalidate_previously_known_audio() {
    let source = noise(123, 96_000);
    let profile = profile(&source, support());
    let mut repeated = source.clone();
    repeated.extend_from_slice(&source);
    let mut repeated_fill = source.clone();
    repeated_fill.extend(noise(901, 8_000));
    repeated_fill.extend_from_slice(&source[START..END]);
    for listener in [repeated, repeated_fill] {
        let out = profile.verify(&listener).unwrap();
        assert_eq!(out.decisions[0].level, Level::Withhold, "{out:?}");
        assert!(out.decisions[0].candidate.is_none());
    }
}

#[test]
fn complete_multi_ad_variant_rejects_reordering_and_unknown_residual_audio() {
    let mut source = noise(123, 96_000);
    source[START..48_000].copy_from_slice(&noise(991, 16_000));
    source[48_000..END].copy_from_slice(&noise(992, 16_000));
    let profile = profile(&source, support());
    assert_eq!(
        profile.verify(&source).unwrap().decisions[0].level,
        Level::StrongCandidate
    );
    let mut reordered = source.clone();
    reordered[START..48_000].copy_from_slice(&source[48_000..END]);
    reordered[48_000..END].copy_from_slice(&source[START..48_000]);
    let mut inserted = source[..48_000].to_vec();
    inserted.extend(noise(993, 8_000));
    inserted.extend_from_slice(&source[48_000..]);
    for listener in [reordered, inserted] {
        let out = profile.verify(&listener).unwrap();
        assert_eq!(out.decisions[0].level, Level::Withhold, "{out:?}");
    }
}

#[test]
fn multi_break_alternatives_require_supported_boundaries_without_merging() {
    for delta in [32, 64, 160, 8_000] {
        let first = noise(123, 148_000);
        let mut second = first[..START].to_vec();
        second.extend(noise(456, END - START + delta));
        second.extend_from_slice(&first[END..]);
        let mut breaks = Vec::new();
        for (id, start, end) in [("first", START, END), ("second", 84_000, 116_000)] {
            let mut refs = Vec::new();
            for (variant, samples, shift) in [("a", &first, 0), ("b", &second, delta)] {
                let shift = if start == START { 0 } else { shift };
                let end_shift = if end == END && variant == "b" {
                    delta
                } else {
                    shift
                };
                refs.push(
                    Reference::from_samples(
                        "source-a",
                        variant,
                        samples,
                        (start + shift) as u64,
                        (end + end_shift) as u64,
                    )
                    .unwrap(),
                );
            }
            breaks.push(BreakProfile::new(id, refs, support()).unwrap());
        }
        let profile = Profile::new(breaks).unwrap();
        for (samples, shift) in [(&first, 0), (&second, delta)] {
            let out = profile.verify(samples).unwrap();
            for (i, d) in out.decisions.iter().enumerate() {
                assert_eq!(d.level, Level::StrongCandidate, "delta={delta}: {out:?}");
                let interval = &d.candidate.as_ref().unwrap().interval;
                let (start, end) = if i == 0 {
                    (START, END + shift)
                } else {
                    (84_000 + shift, 116_000 + shift)
                };
                assert_eq!(
                    (interval.start_sample, interval.end_sample),
                    (start as u64, end as u64)
                );
            }
        }
    }
}

#[test]
fn multiple_adjacent_breaks_stay_separate() {
    let source = noise(123, 128_000);
    let second = Reference::from_samples("source-d", "fill-d", &source, 64_000, 96_000).unwrap();
    let profile = Profile::new(vec![
        BreakProfile::new("break-a", vec![reference(&source)], support()).unwrap(),
        BreakProfile::new("break-d", vec![second], support()).unwrap(),
    ])
    .unwrap();
    let out = profile.verify(&source).unwrap();
    assert_eq!(out.decisions.len(), 2);
    for d in &out.decisions {
        assert_eq!(d.level, Level::StrongCandidate, "{d:?}");
    }
    assert_eq!(
        out.decisions[0]
            .candidate
            .as_ref()
            .unwrap()
            .interval
            .end_sample,
        out.decisions[1]
            .candidate
            .as_ref()
            .unwrap()
            .interval
            .start_sample
    );
}

#[test]
fn conflicting_alternatives_never_union_their_intervals() {
    let source = noise(123, 112_000);
    let other = Reference::from_samples("source-d", "fill-d", &source, 64_000, 80_000).unwrap();
    let profile = Profile::new(vec![
        BreakProfile::new("break-a", vec![reference(&source), other], support()).unwrap(),
    ])
    .unwrap();
    let out = profile.verify(&source).unwrap();
    let d = &out.decisions[0];
    assert_eq!(d.level, Level::Withhold, "{d:?}");
    assert!(d.reasons.contains(&Reason::ConflictingLocalIntervals));
    assert!(d.candidate.is_none());
}

#[test]
fn overlapping_breaks_withhold_even_when_one_has_community_disagreement() {
    let source = noise(123, 112_000);
    let overlap = Reference::from_samples("source-d", "fill-d", &source, 48_000, 80_000).unwrap();
    let profile = Profile::new(vec![
        BreakProfile::new("break-a", vec![reference(&source)], support()).unwrap(),
        BreakProfile::new(
            "break-d",
            vec![overlap],
            labels(&[("label-e", Label::Editorial)]),
        )
        .unwrap(),
    ])
    .unwrap();
    let out = profile.verify(&source).unwrap();
    for d in &out.decisions {
        assert_eq!(d.level, Level::Withhold, "{d:?}");
        assert!(d.reasons.contains(&Reason::OverlappingBreaks));
        assert!(d.candidate.is_none());
    }
}

#[test]
fn slice_and_streaming_paths_agree_with_gain_and_off_grid_shift() {
    let source = noise(123, 96_000);
    let mut marker = ReferenceMarker::new("source-a", "fill-a", START as u64, END as u64).unwrap();
    let mut fp = Fingerprinter::new();
    for block in source.chunks(997) {
        marker.push(&fp.push(block).unwrap()).unwrap();
    }
    marker.push(&fp.finish()).unwrap();
    let streamed = Profile::new(vec![
        BreakProfile::new("break-a", vec![marker.finish().unwrap()], support()).unwrap(),
    ])
    .unwrap();
    let mut listener = noise(556, 1237);
    listener.extend(source.iter().map(|&s| (f64::from(s) * 0.45) as i16));
    let expected = profile(&source, support()).verify(&listener).unwrap();
    let mut scanner = streamed.scanner().unwrap();
    let mut fp = Fingerprinter::new();
    for block in listener.chunks(1499) {
        let chunk = fp.push(block).unwrap();
        let chunk = FingerprintChunk::from_json(&chunk.to_json().unwrap()).unwrap();
        scanner.push(&chunk).unwrap();
    }
    scanner.push(&fp.finish()).unwrap();
    let actual = scanner.finish().unwrap();
    assert_eq!(
        actual.decisions[0].level,
        Level::StrongCandidate,
        "{actual:?}"
    );
    assert_eq!(actual.decisions[0].level, expected.decisions[0].level);
    let interval = &actual.decisions[0].candidate.as_ref().unwrap().interval;
    assert!(interval.start_sample.abs_diff(START as u64 + 1237) <= 64);
    assert!(interval.end_sample.abs_diff(END as u64 + 1237) <= 64);
    assert_eq!(
        interval.start_sample,
        expected.decisions[0]
            .candidate
            .as_ref()
            .unwrap()
            .interval
            .start_sample
    );
    assert_eq!(actual.total_samples, listener.len() as u64);
}

#[test]
fn incomplete_and_failed_streams_cannot_finish_or_retry() {
    let source = noise(123, 96_000);
    let profile = profile(&source, support());
    let mut fp = Fingerprinter::new();
    let chunk = fp.push(&source).unwrap();
    let terminal = fp.finish();
    let mut incomplete = profile.scanner().unwrap();
    incomplete.push(&chunk).unwrap();
    assert!(incomplete.finish().is_err());
    let mut failed = profile.scanner().unwrap();
    failed.push(&chunk).unwrap();
    assert!(failed.push(&chunk).is_err());
    assert!(failed.push(&terminal).is_err());
    assert!(failed.finish().is_err());
    let mut after_eof = profile.scanner().unwrap();
    after_eof.push(&chunk).unwrap();
    after_eof.push(&terminal).unwrap();
    assert!(after_eof.push(&terminal).is_err());
    assert!(after_eof.finish().is_err());
    let mut marker = ReferenceMarker::new("source-a", "fill-a", START as u64, END as u64).unwrap();
    marker.push(&chunk).unwrap();
    assert!(marker.push(&chunk).is_err());
    assert!(marker.push(&terminal).is_err());
    assert!(marker.finish().is_err());
}

#[test]
fn invalid_profile_sizes_ids_and_marks_fail_explicitly() {
    let source = noise(123, 96_000);
    let r = reference(&source);
    assert!(BreakProfile::new("break-a", vec![], vec![]).is_err());
    assert!(BreakProfile::new("bad/id", vec![r.clone()], vec![]).is_err());
    assert!(BreakProfile::new("break-a", vec![r.clone(); MAX_REFERENCES + 1], vec![]).is_err());
    assert!(
        BreakProfile::new(
            "break-a",
            vec![r.clone()],
            vec![support()[0].clone(); MAX_LABELS_PER_BREAK + 1]
        )
        .is_err()
    );
    assert!(
        BreakProfile::new(
            "break-a",
            vec![r.clone()],
            labels(&[("https://private", Label::Sponsor)])
        )
        .is_err()
    );
    let b = BreakProfile::new("break-a", vec![r.clone()], support()).unwrap();
    assert!(Profile::new(vec![]).is_err());
    assert!(Profile::new(vec![b.clone(); MAX_BREAKS + 1]).is_err());
    assert!(Profile::new(vec![b.clone(), b]).is_err());
    let mut refs = Vec::new();
    for i in 0..MAX_REFERENCES {
        refs.push(
            Reference::from_samples(
                &format!("source-{i}"),
                "fill-a",
                &source,
                START as u64,
                END as u64,
            )
            .unwrap(),
        );
    }
    let full = BreakProfile::new("full", refs, support()).unwrap();
    let extra = BreakProfile::new("extra", vec![r], support()).unwrap();
    assert!(Profile::new(vec![full, extra]).is_err());
    assert!(ReferenceMarker::new("source-a", "fill-a", 100, 200).is_err());
    assert!(
        ReferenceMarker::new(
            "source-a",
            "fill-a",
            START as u64,
            START as u64 + 8000 * 121
        )
        .is_err()
    );
    assert!(
        ReferenceMarker::new(
            "source-a",
            "fill-a",
            START as u64,
            MAX_RECORDING_SAMPLES + 1
        )
        .is_err()
    );
    assert!(
        Reference::from_samples(
            "source-a",
            "fill-a",
            &vec![0; 96_000],
            START as u64,
            END as u64
        )
        .is_err()
    );
}

#[test]
fn focused_noise_controls_report_coverage_and_editorial_loss() {
    let source = noise(123, 96_000);
    let profile = profile(&source, support());
    let mut unknown = source.clone();
    unknown[START..END].copy_from_slice(&noise(888, END - START));
    let mut editorial = source.clone();
    editorial[40_000..44_000].copy_from_slice(&noise(999, 4_000));
    let gain = source
        .iter()
        .map(|&s| (f64::from(s) * 0.45) as i16)
        .collect();
    let cases = [
        (source, true),
        (gain, true),
        (unknown, false),
        (editorial, false),
        (noise(777, 96_000), false),
    ];
    let mut hit_samples = 0;
    let mut editorial_loss_samples = 0;
    let mut wrong_candidates = 0;
    let mut resolved_positives = 0;
    for (listener, known) in cases {
        let out = profile.verify(&listener).unwrap();
        if let Some(candidate) = &out.decisions[0].candidate {
            let interval = &candidate.interval;
            if known {
                assert_eq!(out.decisions[0].level, Level::StrongCandidate);
                let overlap = interval
                    .end_sample
                    .min(END as u64)
                    .saturating_sub(interval.start_sample.max(START as u64));
                hit_samples += overlap;
                editorial_loss_samples += interval.end_sample - interval.start_sample - overlap;
                resolved_positives += 1;
            } else {
                editorial_loss_samples += interval.end_sample - interval.start_sample;
                wrong_candidates += 1;
            }
        }
    }
    let expected_sponsor_samples = 2 * (END - START) as u64;
    assert_eq!(resolved_positives, 2);
    assert_eq!(hit_samples, expected_sponsor_samples);
    assert_eq!(editorial_loss_samples, 0);
    assert_eq!(wrong_candidates, 0);
    eprintln!(
        "focused synthetic noise: known coverage={hit_samples}/{expected_sponsor_samples} samples; editorial loss={editorial_loss_samples} samples; wrong candidates={wrong_candidates}; negatives=3"
    );
}

#[test]
fn overlong_chunk_poisoning_is_explicit_without_allocating_a_long_recording() {
    let source = noise(123, 96_000);
    let total = MAX_RECORDING_SAMPLES + 64;
    let frames = (total - acoustic::WINDOW_SAMPLES) / acoustic::HOP_SAMPLES + 1;
    let json = serde_json::json!({
        "algorithm": acoustic::ALGORITHM,
        "clock": "decoded-mono-pcm-8000hz",
        "first_frame": frames,
        "features": [],
        "total_samples": total
    });
    let too_long = FingerprintChunk::from_json(&json.to_string()).unwrap();
    let mut scanner = profile(&source, support()).scanner().unwrap();
    assert!(scanner.push(&too_long).is_err());
    assert!(scanner.finish().is_err());
    let mut marker = ReferenceMarker::new("source-a", "fill-a", START as u64, END as u64).unwrap();
    assert!(marker.push(&too_long).is_err());
    assert!(marker.finish().is_err());
}
