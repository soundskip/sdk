# Verified local variants

`variants` attaches complete known ad fills to logical breaks and verifies them against local decoded mono 8 kHz signed 16-bit PCM. A break can have alternative fills from independent references, including a complete sequence of adjacent ads. A profile can contain several breaks. It requires the existing acoustic whole-gap evidence plus a separate per-window safety check. It leaves the acoustic baseline, its serialized profiles, v0 and v1 unchanged.

## Decisions

- `Level::Withhold`: no complete known fill, ambiguous or repeated evidence, conflicting local intervals, community disagreement, or overlapping breaks. `candidate` is absent.
- `Level::ReviewOnly`: a complete known fill matches, but fewer than two independent community sources support its sponsor label. The candidate is for review only.
- `Level::StrongCandidate`: a complete known fill matches and at least two independent community sources label the break as sponsor. An application may evaluate this evidence under an explicit caller policy. This level never authorizes a skip.

The variant safety check requires every paired spectral window to meet the existing default similarity threshold (0.94), including windows centered across both marked edges. It also vetoes a large local residual in an otherwise near-identical fill. For each paired window, residual is the Euclidean distance between its 16 quantized spectral bands. When the full sequence's root-mean-square residual is at most 4 band units, no window may exceed that RMS plus 4. The floor follows from rounding each normalized band: a pair contributes at most one rounding unit per band, or sqrt(16) = 4 in Euclidean distance. This is an additional conservative evidence policy, not a statistical confidence bound. It applies at every position without a fixed edit-duration cutoff. Broadly changed sequences still require the existing per-window evidence.

The winning alignment must also retain whole-listener uniqueness, agree with the boundary-derived start and preserve the reference's exact marked duration. A high average score cannot compensate for a failed window or localized-discrepancy veto. Failed alignments remain competitors for uniqueness; rejecting one cannot make another unique.

Unknown fills stay withheld even when outside boundaries and community labels agree. Failed attempts never retry with a boundary-only or weaker policy. Alternative references that do not match do not veto a successful known variant. Matching alternatives must agree on exact sample-clock boundaries; disagreement withholds rather than expanding or merging the intervals.

## Local and community evidence

Create `Reference::from_samples(source_id, variant_id, samples, start_sample, end_sample)` for each complete known fill. Include enough informative audio before and after the interval for acoustic anchors. The existing marker rejects silence, stationary features, short intervals and gaps beyond its 15,000-frame limit (approximately 120 seconds). Boundaries use sample counts, not milliseconds.

Pass references and `CommunityLabel { source_id, label }` values to `BreakProfile::new(break_id, references, labels)`, then compose breaks with `Profile::new(breaks)`. `Label` is `Sponsor`, `Editorial` or `Abstain`. Labels concern the complete logical break across its attached variants; a label for one component ad does not label an entire multi-ad break.

`Decision.local` retains acoustic evidence per reference, separately from `Decision.community`. Reference provenance alone is not a community sponsor label. Sponsor labels from any reference source attached to that break do not count toward independent support. Duplicate labels from a source count once; differing labels from that same source are a conflict. Any editorial label or source conflict withholds. Abstentions are reported and contribute no support. Duplicate references with the same source and identical acoustic document and safety windows are scanned once, including when imported under a different variant name.

The caller must establish independent provenance and bind a profile to the correct episode. Source IDs are opaque local identifiers, not authenticated identities or Sybil protection. This API does not infer trust, fetch labels, read provider metadata, or send audio to a server. Local evidence supports acoustic consistency with marked material; community evidence supplies its sponsor meaning. Neither proves that the material is an ad.

## Slice and streaming interfaces

```rust,no_run
use soundskip::variants::{BreakProfile, CommunityLabel, Label, Profile, Reference};

fn verify(source: &[i16], listener: &[i16]) -> Result<(), soundskip::variants::Error> {
    let known = Reference::from_samples("reference-a", "fill-a", source, 32_000, 64_000)?;
    let labels = vec![
        CommunityLabel { source_id: "label-b".into(), label: Label::Sponsor },
        CommunityLabel { source_id: "label-c".into(), label: Label::Sponsor },
    ];
    let profile = Profile::new(vec![BreakProfile::new("break-a", vec![known], labels)?])?;
    let evidence = profile.verify(listener)?;
    // The application owns review and any explicit playback policy.
    assert_eq!(evidence.decisions.len(), 1);
    Ok(())
}
```

For streaming sources, construct `ReferenceMarker::new(source_id, variant_id, start_sample, end_sample)` and feed contiguous `acoustic::FingerprintChunk` values produced by `acoustic::Fingerprinter`. Push the terminal fingerprint chunk, then call `finish()` to obtain a reference. No source PCM is retained. References retain additional spectral windows centered across the marked edges, using the same fingerprint chunks and algorithm.

For streaming listeners, call `profile.scanner()`, push the same contiguous chunks, push the terminal chunk, then call `finish()`. The slice API uses this same path. Use trusted locally generated chunks, or validate cached chunks against the correct source identity and integrity checks. Terminal metadata cannot establish that decoding or transport actually completed. No decisions are available before complete EOF: a repetition later in the recording can invalidate uniqueness. Missing EOF, out-of-order chunks, duplicate terminal chunks or any failed push make that scan unusable; start a new scan rather than continuing after an error.

Adjacent known intervals can be composed as separate breaks when their anchors and complete contents still match. Each independent mark requires its own outside context; changing an adjacent ad can invalidate that context. A complete multi-ad fill can instead be marked as one variant. Unknown material between or within known ads is never added to a candidate. Candidates are never unioned. Cross-break overlap withholds the involved breaks.

## Bounds and limitations

Profiles allow 16 breaks and 32 references in total, with 128 input labels per break. IDs contain 1..64 ASCII letters, digits, `_` or `-`. Source and listener recordings are capped at 24 hours; PCM blocks use at most 262,144 samples. Over-limit input fails explicitly. The existing acoustic scanner bounds reference features, retained listener windows and candidate lists; each variant adds one bounded search with at most nine more windows than its inside anchor. This wrapper multiplies those bounds by at most 32 references. It retains no complete listener recording. CPU cost grows with references, fill duration and listener length; the bounds are not a real-time performance guarantee.

Acoustic matching is approximate, not byte equality. Nominal 64-sample grid uncertainty is not a guaranteed alignment error bound. The per-window rule rejects spectral disagreement that an average can hide. The residual veto additionally rejects local outliers that remain above 0.94, without requiring any exactly equal windows. It may reject a benign local gain adjustment or codec artifact in an otherwise near-identical fill. The quantization floor bounds rounding error only; it does not bound decoder, spectral-analysis or PCM gain-rounding differences, and it does not identify editorial meaning.

Spectrally indistinguishable edits, residuals below the quantization floor, and changes mixed with a broad transformation remain limitations of these quantized features. Once the full sequence's RMS residual exceeds 4, the additional veto cannot distinguish a local edit from variable transformation noise; the unchanged 0.94 per-window rule still applies. The checks cannot prove sample identity or guarantee rejection at any duration. They may withhold genuine gain, re-encoded or off-grid matches; they never retry with a weaker rule. Strict whole-recording uniqueness can withhold genuinely repeated ads. Exact agreement among references deliberately loses coverage when independent boundary marks differ. These conservative choices have not been calibrated on a real-world podcast corpus. Report coverage alongside editorial loss; synthetic negative controls do not establish a general classifier or a broad replacement-recall target.

## Controlled validation

Run `cargo test --locked --test variants -- --nocapture` for the seeded nonmusic-noise tests. They exercise independent alternatives with different lengths, adjacent and multi-ad breaks, gain and off-grid shifts, source deduplication, conflicting labels, abstentions, repetitions, incomplete streams and bounded inputs. Negative controls replace the whole fill or brief portions at the mark's edges and interior, reorder ads, insert unknown material, remove fills, or use unrelated noise. Additional controls vary substitution position, duration, seed and marked length; they require both candidates and raw reference intervals to remain absent. Internal feature-level tests vary every position across several sequence lengths, keep broadly changed high-similarity controls eligible, and ensure vetoed alignments remain uniqueness competitors. Multi-break alternatives exercise different preceding-fill lengths, including a 32-sample phase difference, and require exact boundaries for every accepted break.

The focused matrix measures known sponsor coverage and editorial loss separately: two known positives cover 64,000/64,000 sponsor samples, while three negative controls produce zero wrong candidates and zero editorial-loss samples. These deterministic controls do not estimate real-world accuracy. The separate acoustic simulation's known-inside regression and broad replacement-recall gates answer different questions; this module does not change either gate.

### Retained edge diagnostic

The retained 10 ms edge diagnostic previously produced a StrongCandidate under the per-window-only guard. Its original local PCM hash is `0d09fecde6c94b05d601eb4043545a420c5735ea9061a822e11d5add0f417835`, checked by `experiments/test_variant_edge_probe.py`:

```sh
python3 -m unittest discover -s experiments -p 'test_variant_edge_probe.py'
python3 experiments/variant_edge_probe.py \
  --worker './target/release/examples/p45_worker --engine variants' \
  --scratch target/p45-scratch --output target/variant-edge-probe.json
```

The probe exits 1 while any candidate or raw reference interval survives, including review-only candidates. Its retained substitution is `[55600,55680)` within mark `[21440,55680)`. The last full inside window covers the substitution; two additional complete guard windows center on it. The earlier failure was within supported analysis, not an unsupported endpoint or missing-context blind spot. Independent outside context remains unchanged, so stronger outside-context agreement alone cannot resolve it. The JSON preserves interval evidence, editorial-loss samples and window geometry. The residual veto withholds this unchanged sample.

An exploratory exact-feature veto withheld the original diagnostic but failed after scaling every listener sample by 0.45 or 0.8, truncating toward zero to signed i16 and leaving its references and sponsor labels unchanged. Each gained edit produced a StrongCandidate and 80 raw/candidate editorial-loss samples; both unedited gain controls resolved exactly. Those measurements remain historical, and that equality-based rule was discarded. The residual policy withholds all three edited versions while retaining exact coverage for their unedited controls.

Additional independent codec controls use seeds 1 and 777 with the existing reencode construction. Both unedited controls resolve exactly; four 10 ms interior/end substitutions withhold all raw and candidate intervals. Two attempts to encode the retained edge construction instead fail during generation because the decoded length changes. They are unmeasured generation errors, not matching successes. These small controls do not establish safety for edits combined with arbitrary reencoding.

### Residual policy validation

The variants-only repeated-island command runs all 27 families and every one of the 20 independently seeded 20 ms probes:

```sh
python3 experiments/p45_ci.py --engine variants \
  --worker target/release/examples/p45_worker \
  --scratch target/p45-scratch --output-dir target/p45-variants-ci
```

The controlled residual-policy run passes the selected CI gate: 46 unique cases, zero wrong candidates, zero candidate or raw-reference editorial loss, and unchanged source/worker hashes. Original, alternative, multi-break, adjacent, gain and independent reencode controls retain complete sponsor coverage. All 20 small-island probes withhold. The three documented context-bound API errors remain error rows; only 24/27 main cases are measured, and the strict full gate remains FAILED. The complete 46-case cohort misses 1,092,124 sponsor samples, including intentionally withheld edited fills and unsupported references. This is not a broad recall result.

The 27-family run measures p50/p95 request wall time 80.2/241.6 ms, maximum 535.3 ms, p95 worker CPU 240 ms and worker peak RSS 3,653,632 bytes. These are host measurements, not phone measurements or a latency guarantee.

The acoustic FFmpeg smoke still passes its separate known-inside gate, 14/14, while broad easy recall remains FAILED, 8/12. The additional veto does not run in that baseline. Focused variants tests, all-feature Rust tests, scoped library/binary/test Clippy with warnings denied, formatting, and retained diagnostic hash tests pass.

### Historical results

The independent pre-guard [P4.5 results](../experiments/results-p45.md), including their timing and coverage failures, remain historical. That baseline produced 18 wrong candidates and 360 ms editorial loss in 540 variants cases, with p95 request wall time 228.4 ms. It is not a measurement of the additional veto. The prior broad acoustic replacement target remains FAILED, 400/600; a passing known-inside regression does not replace that target.

## Protocol options

Keep profiles local under a separate experimental SDK API. Publishing acoustic documents or source-linked labels in v1 would change its contract and privacy properties. A future versioned extension could advertise an algorithm-specific profile, decoded sample clock, complete-variant scope, bounded evidence and explicit trust provenance. Review privacy, withdrawal semantics and independent-label policy before standardizing it. No protocol or server changes are required for this local API.
