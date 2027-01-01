use soundskip::alignment::{self, ContextRequirement, Options, Withheld};

fn noise(mut state: u64, count: usize) -> Vec<i16> {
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

fn block_noise(mut state: u64, count: usize) -> Vec<i16> {
    let blocks: Vec<_> = (0..8).map(|i| noise(state + i, 160)).collect();
    let mut result = Vec::new();
    while result.len() < count {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let gain = 1 + (state / 8) % 12;
        result.extend(
            blocks[state as usize % 8]
                .iter()
                .map(|&v| (i64::from(v) * gain as i64 / 12) as i16),
        );
    }
    result.truncate(count);
    result
}

fn warp(source: &[i16], ratio: f64, drift: f64) -> Vec<i16> {
    let mut result = Vec::new();
    let mut position = 0.0;
    while position < (source.len() - 1) as f64 {
        let i = position as usize;
        let f = position - i as f64;
        result.push(((1.0 - f) * f64::from(source[i]) + f * f64::from(source[i + 1])) as i16);
        let local_ratio = ratio + drift * (2.0 * position / source.len() as f64 - 1.0);
        position += 1.0 / local_ratio;
    }
    result
}

fn inside() -> Options {
    Options {
        context: ContextRequirement::InsideOnly,
        ..Options::default()
    }
}

#[test]
fn unchanged_shift_gain_and_speed_drift() {
    for seed in [123, 719, 9081] {
        let source = noise(seed, 12 * 8000);
        let doc = alignment::mark(&source, 4 * 8000, 8 * 8000).unwrap();
        for (ratio, drift) in [
            (1.0, 0.0),
            (0.973, 0.0),
            (1.027, 0.0),
            (1.0, 0.025),
            (1.0, -0.025),
        ] {
            let transformed = warp(&source, ratio, drift);
            let mut local = noise(81, 1237);
            local.extend(transformed.iter().map(|v| (f64::from(*v) * 0.62) as i16));
            let result = alignment::align(&doc, &local, Options::default()).unwrap();
            let interval = result
                .interval
                .unwrap_or_else(|| panic!("seed={seed} ratio={ratio} drift={drift}: {result:?}"));
            let truth = |position: f64| {
                1237.0
                    + ratio * position
                    + drift * (position * position / source.len() as f64 - position)
            };
            let start = truth(4.0 * 8000.0).ceil() as u64 + 2;
            let end = truth(8.0 * 8000.0).floor() as u64 - 2;
            assert!(
                interval.start_sample >= start && interval.end_sample <= end,
                "editorial overlap: {result:?}, truth={start}..{end}"
            );
            let coverage =
                (interval.end_sample - interval.start_sample) as f64 / (end - start) as f64;
            assert!(coverage >= 0.90, "{result:?}, coverage={coverage}");
            assert_eq!(result.verified_blocks, result.inside_blocks);
            assert_eq!(result.withheld, None);
            eprintln!(
                "seed={seed} ratio={ratio} drift={drift}: coverage={coverage:.5}, editorial_samples=0, work={}",
                result.work
            );
        }
    }
}

#[test]
fn replacement_repeated_and_unrelated_withhold() {
    let source = noise(123, 12 * 8000);
    let doc = alignment::mark(&source, 4 * 8000, 8 * 8000).unwrap();
    let mut replaced = source.clone();
    replaced[4 * 8000..8 * 8000].copy_from_slice(&noise(992, 4 * 8000));
    let mut partial = source.clone();
    partial[5 * 8000..7 * 8000].copy_from_slice(&noise(992, 2 * 8000));
    let repeated = [source.clone(), source.clone()].concat();
    let repeated_altered = [source.clone(), warp(&source, 0.973, 0.0)].concat();
    let mut repeated_inside_only = source.clone();
    repeated_inside_only.extend(noise(653, 8000));
    repeated_inside_only.extend_from_slice(&source[4 * 8000..8 * 8000]);
    let removed_middle = [&source[..5 * 8000], &source[7 * 8000..]].concat();
    let reversed_inside = [
        &source[..4 * 8000],
        &source[6 * 8000..8 * 8000],
        &source[4 * 8000..6 * 8000],
        &source[8 * 8000..],
    ]
    .concat();
    for (case, local) in [
        replaced,
        partial,
        repeated,
        repeated_altered,
        repeated_inside_only,
        removed_middle,
        reversed_inside,
        noise(8491, 12 * 8000),
        warp(&source, 1.13, 0.0),
    ]
    .into_iter()
    .enumerate()
    {
        let result = alignment::align(&doc, &local, inside()).unwrap();
        assert!(result.interval.is_none(), "case={case}: {result:?}");
        assert!(result.withheld.is_some());
        assert_ne!(result.withheld, Some(Withheld::WorkLimit));
        if (2..=4).contains(&case) {
            assert_eq!(result.withheld, Some(Withheld::AmbiguousInside));
        }
    }
}

#[test]
fn brief_substitutions_across_seeds_and_locations_withhold() {
    for seed in [123, 719, 9081] {
        let source = block_noise(seed, 12 * 8000);
        let doc = alignment::mark(&source, 4 * 8000, 8 * 8000).unwrap();
        assert!(
            alignment::align(&doc, &source, inside())
                .unwrap()
                .interval
                .is_some()
        );
        for position in [
            4 * 8000 + 1301,
            4 * 8000 + 48 * 128,
            6 * 8000 + 37,
            8 * 8000 - 1601,
        ] {
            let mut reversed = source[position..position + 160].to_vec();
            reversed.reverse();
            for replacement in [noise(seed + 991, 160), reversed] {
                let mut local = source.clone();
                local[position..position + 160].copy_from_slice(&replacement);
                let report = alignment::align(&doc, &local, inside()).unwrap();
                assert!(
                    report.interval.is_none(),
                    "seed={seed}, position={position}: {report:?}"
                );
                assert_ne!(report.withheld, Some(Withheld::WorkLimit));
            }
        }
    }
}

#[test]
fn short_block_seam_insertions_withhold() {
    let mut timing_rejections = 0;
    for seed in [123, 719, 9081] {
        let source = noise(seed, 12 * 8000);
        let doc = alignment::mark(&source, 4 * 8000, 8 * 8000).unwrap();
        let seam = 4 * 8000 + 48 * 128;
        let local = [&source[..seam], &source[seam..seam + 256], &source[seam..]].concat();
        let report = alignment::align(&doc, &local, inside()).unwrap();
        assert!(report.interval.is_none(), "seed={seed}: {report:?}");
        assert_ne!(report.withheld, Some(Withheld::WorkLimit));
        if report.withheld == Some(Withheld::InconsistentTiming) {
            timing_rejections += 1;
        }
    }
    assert!(timing_rejections > 0);
}

#[test]
fn edges_and_missing_context_are_explicit() {
    let source = noise(531, 12 * 8000);
    for (start, end) in [(0, 4 * 8000), (8 * 8000, 12 * 8000), (4 * 8000, 8 * 8000)] {
        let doc = alignment::mark(&source, start as u64, end as u64).unwrap();
        let opts = Options {
            context: ContextRequirement::AtLeastOne,
            ..Options::default()
        };
        assert!(
            alignment::align(&doc, &source, opts)
                .unwrap()
                .interval
                .is_some()
        );
        if start == 0 || end == source.len() {
            assert_eq!(
                alignment::align(&doc, &source, Options::default())
                    .unwrap()
                    .withheld,
                Some(Withheld::MissingContext)
            );
        }
        let local = &source[start..end];
        assert!(
            alignment::align(&doc, local, Options::default())
                .unwrap()
                .interval
                .is_none()
        );
        let result = alignment::align(&doc, local, inside()).unwrap();
        let interval = result.interval.unwrap_or_else(|| panic!("{result:?}"));
        assert!(interval.start_sample > 0);
        assert!(interval.end_sample < local.len() as u64);
        let altered = warp(&source, 1.027, 0.0);
        let result = alignment::align(&doc, &altered, opts).unwrap();
        let interval = result
            .interval
            .unwrap_or_else(|| panic!("altered edge: {result:?}"));
        assert!(interval.start_sample >= (start as f64 * 1.027).ceil() as u64);
        assert!(interval.end_sample <= (end as f64 * 1.027).floor() as u64);
    }
    let doc = alignment::mark(&source, 4 * 8000, 8 * 8000).unwrap();
    for local in [&source[4 * 8000..], &source[..8 * 8000]] {
        assert_eq!(
            alignment::align(&doc, local, Options::default())
                .unwrap()
                .withheld,
            Some(Withheld::MissingContext)
        );
        let opts = Options {
            context: ContextRequirement::AtLeastOne,
            ..Options::default()
        };
        assert!(
            alignment::align(&doc, local, opts)
                .unwrap()
                .interval
                .is_some()
        );
    }
}

#[test]
fn minimum_mark_and_boundary_grid_phases_stay_inside() {
    let source = noise(491, 4 * 8000);
    let start = 19;
    let end = start + 19_328;
    assert!(alignment::mark(&source, start, end - 1).is_err());
    let doc = alignment::mark(&source, start, end).unwrap();
    for shift in [0, 31, 63] {
        let mut local = noise(826, shift);
        local.extend_from_slice(&source);
        let result = alignment::align(&doc, &local, inside()).unwrap();
        let interval = result
            .interval
            .unwrap_or_else(|| panic!("shift={shift}: {result:?}"));
        assert!(interval.start_sample >= start + shift as u64);
        assert!(interval.end_sample <= end + shift as u64);
    }
}

#[test]
fn exact_detail_keeps_evidence_at_the_strict_work_boundary() {
    let source = noise(53, 12 * 8000);
    let doc = alignment::mark(&source, 4 * 8000, 8 * 8000).unwrap();
    let complete = alignment::align(&doc, &source, inside()).unwrap();
    assert!(complete.interval.is_some(), "{complete:?}");
    assert_eq!(complete.verified_blocks, complete.inside_blocks);
    for (limit, succeeds) in [(complete.work, true), (complete.work - 1, false)] {
        let bounded = alignment::align(
            &doc,
            &source,
            Options {
                max_work: limit,
                ..inside()
            },
        )
        .unwrap();
        assert_eq!(bounded.work, limit);
        assert_eq!(bounded.inside_blocks, complete.inside_blocks);
        assert_eq!(bounded.verified_blocks, complete.verified_blocks);
        assert_eq!(bounded.minimum_similarity, complete.minimum_similarity);
        if succeeds {
            assert_eq!(bounded.interval, complete.interval);
            assert_eq!(bounded.withheld, None);
        } else {
            assert!(bounded.interval.is_none());
            assert_eq!(bounded.withheld, Some(Withheld::WorkLimit));
        }
    }
}

#[test]
fn satisfied_context_does_not_spend_budget_on_optional_search() {
    let source = noise(53, 12 * 8000);
    let doc = alignment::mark(&source, 4 * 8000, 8 * 8000).unwrap();
    let both = alignment::align(&doc, &source, Options::default()).unwrap();
    assert!(both.interval.is_some());
    let one = alignment::align(
        &doc,
        &source,
        Options {
            context: ContextRequirement::AtLeastOne,
            max_work: both.work - 1,
        },
    )
    .unwrap();
    assert!(one.interval.is_some(), "{one:?}");
    assert_eq!(one.matched_contexts, 1);
    let incomplete = alignment::align(
        &doc,
        &source,
        Options {
            max_work: both.work - 1,
            ..Options::default()
        },
    )
    .unwrap();
    assert_eq!(incomplete.withheld, Some(Withheld::WorkLimit));
    assert!(incomplete.interval.is_none());
}

#[test]
#[ignore = "bounded CPU/RSS benchmark; run release --ignored --nocapture"]
fn bounded_alignment_benchmark() {
    use std::time::Instant;
    let reference = noise(123, 12 * 8000);
    let started = Instant::now();
    let doc = alignment::mark(&reference, 4 * 8000, 8 * 8000).unwrap();
    eprintln!("mark 4s span: {:?}", started.elapsed());
    for seconds in [12, 60, 600] {
        let mut local = noise(919, seconds * 8000);
        let shift = if seconds == 12 { 0 } else { 3 * 8000 };
        local[shift..shift + reference.len()].copy_from_slice(&reference);
        let started = Instant::now();
        let report = alignment::align(&doc, &local, Options::default()).unwrap();
        let elapsed = started.elapsed();
        let interval = report.interval.unwrap_or_else(|| panic!("{report:?}"));
        assert!(interval.start_sample >= (shift + 4 * 8000) as u64);
        assert!(interval.end_sample <= (shift + 8 * 8000) as u64);
        eprintln!(
            "local={seconds}s elapsed={elapsed:?} work={} covered_samples={} editorial_samples=0",
            report.work,
            interval.end_sample - interval.start_sample
        );
    }
}

#[test]
fn bounds_silence_and_work_limits_fail_closed() {
    assert!(alignment::mark(&vec![0; 4 * 8000], 0, 4 * 8000).is_err());
    assert!(alignment::mark(&noise(1, 4 * 8000), 10, 4 * 8000 + 1).is_err());
    assert!(alignment::mark(&noise(1, 8000), 0, 8000).is_err());
    let source = noise(53, 12 * 8000);
    let doc = alignment::mark(&source, 4 * 8000, 8 * 8000).unwrap();
    let tone: Vec<i16> = (0..4 * 8000)
        .map(|i| ((i as f64 * 0.37).sin() * 8000.0) as i16)
        .collect();
    assert!(alignment::mark(&tone, 0, tone.len() as u64).is_err());
    assert!(alignment::align(&doc, &vec![0; 600 * 8000 + 1], inside()).is_err());
    assert!(alignment::mark(&vec![0; 121 * 8000], 0, 121 * 8000).is_err());
    for limit in [0, 10, 10000, 200000] {
        let result = alignment::align(
            &doc,
            &source,
            Options {
                max_work: limit,
                ..inside()
            },
        )
        .unwrap();
        assert_eq!(result.withheld, Some(Withheld::WorkLimit));
        assert_eq!(result.work, limit);
        assert!(result.interval.is_none());
        if limit == 200000 {
            assert_eq!(result.verified_blocks, result.inside_blocks);
        }
        if result.verified_blocks == 0 {
            assert_eq!(result.minimum_similarity, 0.0);
        }
    }
}
