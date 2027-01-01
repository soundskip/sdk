use soundskip::acoustic::{
    self, AnchorDocument, FingerprintChunk, FingerprintIndex, Fingerprinter, GapEvidence, Policy,
    Scanner, Withheld,
};

fn noise(seed: u64, count: usize) -> Vec<i16> {
    let mut state = seed;
    let mut smooth = 0.0;
    let mut previous = 0.0;
    (0..count)
        .map(|i| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let white = (state as i32 as f64) / i32::MAX as f64;
            let t = i as f64 / 8000.0;
            let pole = 0.25 + 0.65 * (t * 1.73).sin().powi(2);
            smooth = pole * smooth + (1.0 - pole) * white;
            let high = white - previous;
            previous = white;
            let value = 0.55 * smooth + 0.2 * (t * 2.91).sin().powi(2) * high;
            (value * 18000.0) as i16
        })
        .collect()
}

fn document(audio: &[i16], inside: bool) -> AnchorDocument {
    let index = FingerprintIndex::from_samples(audio).unwrap();
    acoustic::mark(&index, 4 * 8000 + 19, 8 * 8000 + 43, inside).unwrap()
}

fn scan(doc: AnchorDocument, audio: &[i16], policy: Policy) -> acoustic::Resolution {
    let mut fp = Fingerprinter::new();
    let mut scanner = Scanner::new(doc, policy).unwrap();
    for block in audio.chunks(997) {
        let chunk = fp.push(block).unwrap();
        let chunk = FingerprintChunk::from_json(&chunk.to_json().unwrap()).unwrap();
        scanner.push(&chunk).unwrap();
    }
    scanner.push(&fp.finish()).unwrap();
    scanner.finish().unwrap()
}

#[test]
#[ignore = "short CPU benchmark; run release --ignored --nocapture"]
fn seeded_noise_acoustic_benchmark() {
    use std::{hint::black_box, time::Instant};

    let audio = noise(123, 120 * 8000);
    let doc = document(&audio[..12 * 8000], true);
    for _ in 0..3 {
        let started = Instant::now();
        let mut fp = Fingerprinter::new();
        let mut chunks = Vec::new();
        for block in audio.chunks(16_000) {
            chunks.push(fp.push(black_box(block)).unwrap());
        }
        chunks.push(fp.finish());
        let extraction = started.elapsed();

        let started = Instant::now();
        let mut scanner = Scanner::new(doc.clone(), Policy::default()).unwrap();
        for chunk in &chunks {
            scanner.push(black_box(chunk)).unwrap();
        }
        let result = scanner.finish().unwrap();
        let scanning = started.elapsed();
        assert_eq!(result.gap, GapEvidence::KnownMarkedAudio);
        let interval = result.interval.as_ref().unwrap();
        assert!(interval.start_sample.abs_diff(4 * 8000 + 19) <= 64);
        assert!(interval.end_sample.abs_diff(8 * 8000 + 43) <= 64);
        eprintln!("120s seeded noise: extraction={extraction:?}, cached_scan={scanning:?}");
        for evidence in [
            &result.before,
            &result.after,
            result.inside.as_ref().unwrap(),
        ] {
            eprintln!(
                "evidence bits: best={:016x}, runner={:016x}, unique={}, frame={:?}",
                evidence.best_similarity.to_bits(),
                evidence.runner_up_similarity.to_bits(),
                evidence.unique,
                evidence.frame,
            );
        }
        black_box(result);
    }
}

#[test]
fn gain_and_off_grid_shift_preserve_known_audio() {
    let source = noise(123, 12 * 8000);
    let doc = document(&source, true);
    let doc = AnchorDocument::from_json(&doc.to_json().unwrap()).unwrap();
    for shift in [0, 1, 31, 63, 1237] {
        let mut listener = noise(991, shift);
        listener.extend(source.iter().map(|&v| (f64::from(v) * 0.45) as i16));
        let result = scan(doc.clone(), &listener, Policy::default());
        let interval = result
            .interval
            .as_ref()
            .unwrap_or_else(|| panic!("shift={shift}, result={result:?}"));
        assert_eq!(result.gap, GapEvidence::KnownMarkedAudio);
        assert!(
            interval.start_sample.abs_diff(4 * 8000 + 19 + shift as u64) <= 64,
            "{result:?}"
        );
        assert!(
            interval.end_sample.abs_diff(8 * 8000 + 43 + shift as u64) <= 64,
            "{result:?}"
        );
    }
}

#[test]
fn replacement_is_withheld_even_at_identical_timestamps() {
    let source = noise(123, 12 * 8000);
    let doc = document(&source, true);
    let mut listener = source.clone();
    listener[4 * 8000 + 19..8 * 8000 + 43].copy_from_slice(&noise(54321, 4 * 8000 + 24));
    let result = scan(doc.clone(), &listener, Policy::default());
    assert!(result.before.unique && result.after.unique, "{result:?}");
    assert_eq!(result.gap, GapEvidence::Unknown);
    assert_eq!(result.withheld, Some(Withheld::UnknownGap));
    assert!(result.interval.is_none());
    let boundary_only = scan(
        doc,
        &listener,
        Policy {
            require_known_inside: false,
            ..Policy::default()
        },
    );
    assert!(boundary_only.interval.is_some());
    assert_eq!(boundary_only.gap, GapEvidence::Unknown);
}

#[test]
fn removed_gap_and_changed_duration_are_not_skips() {
    // Grid-aligned splice allows exact zero-length evidence, independent of analysis-window offsets.
    let source = noise(123, 12 * 8000);
    let index = FingerprintIndex::from_samples(&source).unwrap();
    let doc = acoustic::mark(&index, 4 * 8000, 8 * 8000, true).unwrap();
    let mut listener = source[..4 * 8000].to_vec();
    listener.extend_from_slice(&source[8 * 8000..]);
    let result = scan(doc.clone(), &listener, Policy::default());
    assert_eq!(result.gap, GapEvidence::Removed, "{result:?}");
    assert!(result.interval.is_none());
    let mut listener = source[..4 * 8000].to_vec();
    listener.extend(noise(919, 2 * 8000));
    listener.extend_from_slice(&source[8 * 8000..]);
    let result = scan(doc, &listener, Policy::default());
    assert_eq!(result.withheld, Some(Withheld::UnknownGap), "{result:?}");
}

#[test]
fn full_listener_repetitions_and_unrelated_audio_abstain() {
    let source = noise(123, 12 * 8000);
    let doc = document(&source, true);
    let mut repeated = source.clone();
    repeated.extend_from_slice(&source);
    let result = scan(doc.clone(), &repeated, Policy::default());
    assert_eq!(result.withheld, Some(Withheld::MissingOrAmbiguousBoundary));
    assert!(!result.before.unique && !result.after.unique, "{result:?}");
    let result = scan(doc, &noise(999, source.len()), Policy::default());
    assert!(result.interval.is_none(), "{result:?}");
}

#[test]
fn silent_stationary_and_short_marks_are_rejected() {
    for source in [
        vec![0; 12 * 8000],
        vec![1000; 12 * 8000],
        (0..12 * 8000)
            .map(|i| (8000.0 * (i as f64 * 0.2).sin()) as i16)
            .collect(),
    ] {
        let index = FingerprintIndex::from_samples(&source).unwrap();
        assert!(acoustic::mark(&index, 4 * 8000, 8 * 8000, true).is_err());
    }
    let source = noise(123, 12 * 8000);
    let index = FingerprintIndex::from_samples(&source).unwrap();
    assert!(acoustic::mark(&index, 1, 2000, false).is_err());
    assert!(acoustic::mark(&index, 4 * 8000, 4 * 8000, false).is_err());
    assert!(acoustic::mark(&index, 4 * 8000, 4 * 8000 + 100, true).is_err());
    assert!(acoustic::mark(&index, 4 * 8000, source.len() as u64, false).is_err());
}

#[test]
fn unknown_gap_requires_explicit_policy_opt_in() {
    let source = noise(123, 12 * 8000);
    let result = scan(document(&source, false), &source, Policy::default());
    assert_eq!(result.withheld, Some(Withheld::UnknownGap));
    assert_eq!(result.gap, GapEvidence::Unknown);
}

#[test]
fn serialized_data_is_strictly_validated() {
    let source = noise(123, 12 * 8000);
    let doc = document(&source, true).to_json().unwrap();
    assert!(AnchorDocument::from_json(&doc.replace(acoustic::ALGORITHM, "provider-hint")).is_err());
    assert!(AnchorDocument::from_json(&doc.replacen('{', "{\"unexpected\":0,", 1)).is_err());
    assert!(
        AnchorDocument::from_json(&doc.replacen('{', "{\"algorithm\":\"duplicate\",", 1)).is_err()
    );
    let mut value: serde_json::Value = serde_json::from_str(&doc).unwrap();
    value["before_to_start"] = 1.into();
    assert!(AnchorDocument::from_json(&value.to_string()).is_err());
    value = serde_json::from_str(&doc).unwrap();
    value["before"]["features"][0]["bands"][0] = 128.into();
    assert!(AnchorDocument::from_json(&value.to_string()).is_err());
    value = serde_json::from_str(&doc).unwrap();
    value["marked_gap_samples"] = 12.into();
    assert!(AnchorDocument::from_json(&value.to_string()).is_err());
    let mut fp = Fingerprinter::new();
    let chunk = fp.push(&source[..3000]).unwrap();
    let mut value: serde_json::Value = serde_json::from_str(&chunk.to_json().unwrap()).unwrap();
    value["total_samples"] = 1.into();
    assert!(FingerprintChunk::from_json(&value.to_string()).is_err());
}

#[test]
fn direct_serde_validates_cache_chunks_and_terminal_clock_count() {
    let source = noise(123, 9001);
    let mut fp = Fingerprinter::new();
    let chunk = fp.push(&source).unwrap();
    assert_eq!(chunk.first_frame(), 0);
    assert_eq!(chunk.clock(), acoustic::Clock::DecodedMonoPcm8000Hz);
    assert_eq!(chunk.total_samples(), None);
    let json = serde_json::to_string(&chunk).unwrap();
    let restored: FingerprintChunk = serde_json::from_str(&json).unwrap();
    assert_eq!(restored.frame_count(), chunk.frame_count());
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    for (field, invalid) in [
        ("algorithm", serde_json::json!("unverified")),
        ("clock", serde_json::json!("mp3-frames")),
        ("first_frame", serde_json::json!(u64::MAX)),
        ("total_samples", serde_json::json!(1)),
        ("features", serde_json::json!([{"bands": vec![1; 16]}])),
    ] {
        let mut invalid_value = value.clone();
        invalid_value[field] = invalid;
        assert!(
            serde_json::from_value::<FingerprintChunk>(invalid_value).is_err(),
            "{field}"
        );
    }
    assert!(
        serde_json::from_str::<FingerprintChunk>(&json.replacen(
            '{',
            "{\"clock\":\"decoded-mono-pcm-8000hz\",",
            1
        ))
        .is_err()
    );
    assert!(
        serde_json::from_str::<FingerprintChunk>(&json.replacen('{', "{\"unknown\":0,", 1))
            .is_err()
    );
    let mut missing_clock = value;
    missing_clock.as_object_mut().unwrap().remove("clock");
    assert!(serde_json::from_value::<FingerprintChunk>(missing_clock).is_err());
    let terminal = fp.finish();
    assert_eq!(terminal.first_frame(), chunk.frame_count() as u64);
    assert_eq!(terminal.total_samples(), Some(9001));
    assert_eq!(terminal.frame_count(), 0);
    assert_eq!(terminal.clock(), acoustic::Clock::DecodedMonoPcm8000Hz);
    let restored: FingerprintChunk =
        serde_json::from_str(&serde_json::to_string(&terminal).unwrap()).unwrap();
    assert_eq!(restored.total_samples(), Some(9001));
    assert_eq!(restored.first_frame(), terminal.first_frame());
}

#[test]
fn incomplete_noncontiguous_and_failed_scans_never_resolve() {
    let source = noise(123, 12 * 8000);
    let doc = document(&source, true);
    let mut scanner = Scanner::new(doc.clone(), Policy::default()).unwrap();
    let mut fp = Fingerprinter::new();
    let first = fp.push(&source[..8000]).unwrap();
    scanner.push(&first).unwrap();
    assert!(scanner.finish().is_err());
    let mut scanner = Scanner::new(doc.clone(), Policy::default()).unwrap();
    scanner.push(&first).unwrap();
    assert!(scanner.push(&first).is_err());
    assert!(scanner.push(&fp.finish()).is_err());
    assert!(scanner.finish().is_err());
    assert!(
        Scanner::new(
            doc,
            Policy {
                min_similarity: f64::NAN,
                ..Policy::default()
            }
        )
        .is_err()
    );
}

#[test]
fn feature_extraction_is_independent_of_block_boundaries() {
    let source = noise(123, 9001);
    let extract = |size| {
        let mut fp = Fingerprinter::new();
        let mut features = Vec::new();
        for block in source.chunks(size) {
            let value: serde_json::Value =
                serde_json::from_str(&fp.push(block).unwrap().to_json().unwrap()).unwrap();
            features.extend(value["features"].as_array().unwrap().clone());
        }
        let terminal: serde_json::Value =
            serde_json::from_str(&fp.finish().to_json().unwrap()).unwrap();
        (features, terminal)
    };
    assert_eq!(extract(1), extract(997));
    assert_eq!(extract(997), extract(9001));
    let mut fp = Fingerprinter::new();
    assert!(fp.push(&vec![0; 262145]).is_err());
}

#[test]
fn short_inside_replacement_is_not_hidden_by_whole_gap_average() {
    let source = noise(123, 12 * 8000);
    let mut listener = source.clone();
    listener[6 * 8000..6 * 8000 + 1280].copy_from_slice(&noise(9182, 1280));
    let result = scan(document(&source, true), &listener, Policy::default());
    assert_eq!(result.withheld, Some(Withheld::UnknownGap), "{result:?}");
    assert!(result.interval.is_none());
}

#[test]
fn streaming_marker_matches_index_without_retaining_the_source() {
    let source = noise(123, 12 * 8000);
    let mut fp = Fingerprinter::new();
    let mut marker = acoustic::Marker::new(4 * 8000 + 19, 8 * 8000 + 43, true).unwrap();
    for block in source.chunks(997) {
        marker.push(&fp.push(block).unwrap()).unwrap();
    }
    marker.push(&fp.finish()).unwrap();
    assert_eq!(
        marker.finish().unwrap().to_json().unwrap(),
        document(&source, true).to_json().unwrap()
    );
    assert!(acoustic::Marker::new(1, 30000, false).is_err());
    assert!(acoustic::Marker::new(32000, 32000, true).is_err());
    assert!(acoustic::Marker::new(32000, 32001, true).is_err());
    assert!(
        acoustic::Marker::new(32000, 64000, true)
            .unwrap()
            .finish()
            .is_err()
    );
    let mut fp = Fingerprinter::new();
    let chunk = fp.push(&source[..8000]).unwrap();
    let mut marker = acoustic::Marker::new(32000, 64000, true).unwrap();
    marker.push(&chunk).unwrap();
    assert!(marker.push(&chunk).is_err());
    assert!(marker.finish().is_err());
}

#[test]
fn off_grid_removed_gap_is_within_quantization_not_a_tiny_skip() {
    let source = noise(123, 12 * 8000);
    let mut listener = source[..4 * 8000 + 19].to_vec();
    listener.extend_from_slice(&source[8 * 8000 + 43..]);
    let result = scan(document(&source, true), &listener, Policy::default());
    assert_eq!(result.gap, GapEvidence::Removed, "{result:?}");
    assert!(result.interval.is_none());
}

#[test]
fn ffmpeg_lossy_reencodes_nonmusic_noise() {
    use std::process::Command;
    if Command::new("ffmpeg").arg("-version").output().is_err() {
        eprintln!("FFmpeg unavailable; controlled lossy test skipped");
        return;
    }
    let source = noise(123, 12 * 8000);
    let directory = tempfile::tempdir().unwrap();
    let raw = directory.path().join("noise.s16");
    std::fs::write(
        &raw,
        source
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>(),
    )
    .unwrap();
    for (codec, bitrate, extension) in [("libmp3lame", "24k", "mp3"), ("aac", "32k", "m4a")] {
        let encoded = directory.path().join(format!("noise.{extension}"));
        let status = Command::new("ffmpeg")
            .args([
                "-v", "error", "-y", "-f", "s16le", "-ar", "8000", "-ac", "1", "-i",
            ])
            .arg(&raw)
            .args(["-c:a", codec, "-b:a", bitrate])
            .arg(&encoded)
            .status()
            .unwrap();
        assert!(status.success());
        let output = Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(encoded)
            .args(["-f", "s16le", "-ar", "8000", "-ac", "1", "pipe:1"])
            .output()
            .unwrap();
        assert!(output.status.success());
        let decoded: Vec<i16> = output
            .stdout
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b))
            .collect();
        let result = scan(document(&source, true), &decoded, Policy::default());
        eprintln!("{codec} {bitrate}: {result:?}");
        let interval = result
            .interval
            .as_ref()
            .unwrap_or_else(|| panic!("{codec}: {result:?}"));
        assert_eq!(result.gap, GapEvidence::KnownMarkedAudio);
        assert!(interval.start_sample.abs_diff(4 * 8000 + 19) <= 64);
        assert!(interval.end_sample.abs_diff(8 * 8000 + 43) <= 64);
        let mut shifted = noise(991, 37);
        shifted.extend(
            decoded
                .iter()
                .map(|&sample| (f64::from(sample) * 0.6) as i16),
        );
        let combined = scan(document(&source, true), &shifted, Policy::default());
        let interval = combined
            .interval
            .as_ref()
            .unwrap_or_else(|| panic!("{codec} plus gain/shift: {combined:?}"));
        assert!(interval.start_sample.abs_diff(4 * 8000 + 19 + 37) <= 64);
        assert!(interval.end_sample.abs_diff(8 * 8000 + 43 + 37) <= 64);
    }
}
