use std::{
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
};

use clap::{Parser, ValueEnum};
use serde::Deserialize;
use serde_json::{Value, json};
use soundskip::{
    Manifest, PcmAudio, acoustic,
    stream::{PcmStreamResolver, StreamEnd},
};

const BLOCK_SAMPLES: usize = 32_768;
const MAX_REQUEST_BYTES: usize = 1024 * 1024;
const KEY: &str = "simulation";

type Failure = Box<dyn std::error::Error>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
enum Engine {
    Exact,
    #[default]
    Acoustic,
    AcousticBoundaryOnly,
}

#[derive(Parser)]
struct Args {
    /// Boundary-only proposals cannot establish what is inside the gap.
    #[arg(long, value_enum, default_value = "acoustic")]
    engine: Engine,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    schema_version: u32,
    reference: PathBuf,
    local: PathBuf,
    marks: Vec<[u32; 2]>,
    clock: String,
    complete: bool,
}

fn response(status: &str, reason: impl ToString) -> Value {
    json!({"status": status, "predicted": [], "reason": reason.to_string()})
}

fn wav_blocks(
    path: &Path,
    mut accept: impl FnMut(&[i16]) -> Result<(), Failure>,
) -> Result<(), Failure> {
    let mut reader = hound::WavReader::open(path)?;
    let spec = reader.spec();
    if spec.channels != 1
        || spec.sample_rate != 8000
        || spec.bits_per_sample != 16
        || spec.sample_format != hound::SampleFormat::Int
        || reader.duration() > 86400 * 8000
    {
        return Err("expected at most 24 hours of signed i16 mono 8000 Hz PCM WAV".into());
    }
    let mut block = Vec::with_capacity(BLOCK_SAMPLES);
    for sample in reader.samples::<i16>() {
        block.push(sample?);
        if block.len() == BLOCK_SAMPLES {
            accept(&block)?;
            block.clear();
        }
    }
    if !block.is_empty() {
        accept(&block)?;
    }
    Ok(())
}

fn exact(request: &Request) -> Result<Value, Failure> {
    let reference = PcmAudio::read_wav(&request.reference)?;
    let mut manifest = Manifest {
        version: 0,
        episode_key: KEY.into(),
        segments: Vec::new(),
    };
    for &[start, end] in &request.marks {
        match soundskip::mark(&reference, KEY, start, end) {
            Ok(mark) => manifest.segments.extend(mark.segments),
            Err(error) => return Ok(response("abstain", error)),
        }
    }
    let mut resolver = PcmStreamResolver::new(KEY, &manifest)?;
    wav_blocks(&request.local, |block| {
        resolver.push(block)?;
        Ok(())
    })?;
    match resolver.finish(StreamEnd::Complete) {
        Ok(result) => Ok(json!({
            "status": "resolved",
            "predicted": result.segments.iter().map(|s| [s.start_ms, s.end_ms]).collect::<Vec<_>>(),
            "evidence": {"engine": "exact", "algorithm": soundskip::ALGORITHM,
                "clock": "decoded-pcm-ms", "wholeListenerComplete": true,
                "knownInsideRequired": false, "boundaryOnly": true}
        })),
        Err(error) => Ok(response("abstain", error)),
    }
}

fn acoustic(request: &Request, boundary_only: bool) -> Result<Value, Failure> {
    let policy = acoustic::Policy {
        require_known_inside: !boundary_only,
        ..acoustic::Policy::default()
    };
    let mut markers = Vec::new();
    for &[start, end] in &request.marks {
        match acoustic::Marker::new(u64::from(start) * 8, u64::from(end) * 8, !boundary_only) {
            Ok(marker) => markers.push(marker),
            Err(error) => return Ok(response("abstain", error)),
        }
    }
    let mut fingerprinter = acoustic::Fingerprinter::new();
    wav_blocks(&request.reference, |block| {
        let chunk = fingerprinter.push(block)?;
        for marker in &mut markers {
            marker.push(&chunk)?;
        }
        Ok(())
    })?;
    let terminal = fingerprinter.finish();
    let mut scanners = Vec::new();
    for mut marker in markers {
        marker.push(&terminal)?;
        let document = match marker.finish() {
            Ok(document) => document,
            Err(error) => return Ok(response("abstain", error)),
        };
        scanners.push(acoustic::Scanner::new(document, policy)?);
    }
    let mut fingerprinter = acoustic::Fingerprinter::new();
    wav_blocks(&request.local, |block| {
        let chunk = fingerprinter.push(block)?;
        for scanner in &mut scanners {
            scanner.push(&chunk)?;
        }
        Ok(())
    })?;
    let terminal = fingerprinter.finish();
    let mut evidence = Vec::new();
    let mut predicted = Vec::new();
    let mut withheld = false;
    for mut scanner in scanners {
        scanner.push(&terminal)?;
        let result = scanner.finish()?;
        withheld |= result.withheld.is_some();
        if let Some(interval) = &result.interval {
            // Contract intervals use integer milliseconds; retain sample precision in evidence.
            predicted.push([interval.start_sample / 8, interval.end_sample / 8]);
        }
        let match_evidence = |value: &acoustic::MatchEvidence| {
            json!({"bestSimilarity": value.best_similarity,
                "runnerUpSimilarity": value.runner_up_similarity,
                "unique": value.unique, "frame": value.frame})
        };
        evidence.push(json!({
            "clock": result.clock,
            "before": match_evidence(&result.before),
            "after": match_evidence(&result.after),
            "inside": result.inside.as_ref().map(match_evidence),
            "gap": format!("{:?}", result.gap),
            "withheld": result.withheld.map(|value| format!("{value:?}")),
            "totalSamples": result.total_samples,
            "interval": result.interval.as_ref().map(|value| json!({
                "startSample": value.start_sample, "endSample": value.end_sample,
                "uncertaintySamples": value.uncertainty_samples}))
        }));
    }
    predicted.sort_unstable();
    withheld |= predicted.windows(2).any(|pair| pair[0][1] > pair[1][0]);
    if withheld {
        // Partial success must not hide a missing or ambiguous mark in the same request.
        predicted.clear();
    }
    Ok(json!({
        "status": if withheld { "abstain" } else { "resolved" },
        "predicted": predicted,
        "reason": if withheld { "one or more marks withheld or overlapping" } else { "complete listener scan" },
        "evidence": {"engine": if boundary_only { "acoustic-boundary-only" } else { "acoustic" },
            "algorithm": acoustic::ALGORITHM, "clock": "decoded-pcm-ms", "wholeListenerComplete": true,
            "knownInsideRequired": policy.require_known_inside, "boundaryOnly": boundary_only,
            "minSimilarity": policy.min_similarity, "minMargin": policy.min_margin,
            "marks": evidence}
    }))
}

fn resolve(request: Request, engine: Engine) -> Result<Value, Failure> {
    if request.schema_version != 1 || request.clock != "decoded-pcm-ms" {
        return Ok(response("error", "unsupported schemaVersion or clock"));
    }
    if request.marks.is_empty()
        || request.marks.len() > soundskip::MAX_SEGMENTS
        || request
            .marks
            .iter()
            .any(|&[a, b]| a >= b || b > soundskip::MAX_TIME_MS)
        || request.marks.windows(2).any(|pair| pair[0][1] > pair[1][0])
    {
        return Ok(response(
            "error",
            "expected ordered, disjoint, nonempty marks within 24 hours",
        ));
    }
    if !request.complete {
        return Ok(response(
            "abstain",
            "incomplete listener; no finalization or candidates",
        ));
    }
    match engine {
        Engine::Exact => exact(&request),
        Engine::Acoustic => acoustic(&request, false),
        Engine::AcousticBoundaryOnly => acoustic(&request, true),
    }
}

fn serve(mut input: impl BufRead, mut output: impl Write, engine: Engine) -> Result<(), Failure> {
    let mut line = Vec::new();
    loop {
        line.clear();
        // Bound allocation before JSON parsing, including when the sender omits a newline.
        let mut oversized = false;
        loop {
            let available = input.fill_buf()?;
            if available.is_empty() {
                break;
            }
            let count = available
                .iter()
                .position(|&b| b == b'\n')
                .map_or(available.len(), |n| n + 1);
            if line.len() + count <= MAX_REQUEST_BYTES && !oversized {
                line.extend_from_slice(&available[..count]);
            } else {
                oversized = true;
            }
            let end = available[count - 1] == b'\n';
            input.consume(count);
            if end {
                break;
            }
        }
        if line.is_empty() && !oversized {
            break;
        }
        let result = if oversized {
            response("error", "request exceeds 1 MiB")
        } else {
            match serde_json::from_slice::<Request>(&line) {
                Ok(request) => {
                    resolve(request, engine).unwrap_or_else(|error| response("error", error))
                }
                Err(error) => response("error", error),
            }
        };
        serde_json::to_writer(&mut output, &result)?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
    Ok(())
}

fn main() -> Result<(), Failure> {
    let args = Args::parse();
    serve(io::stdin().lock(), io::stdout().lock(), args.engine)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> Vec<i16> {
        let mut state = 91287_u64;
        (0..8000 * 8)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state as i16) / 3
            })
            .collect()
    }

    fn wav(path: &Path, samples: &[i16]) {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 8000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(path, spec).unwrap();
        for &sample in samples {
            writer.write_sample(sample).unwrap();
        }
        writer.finalize().unwrap();
    }

    fn run(reference: &[i16], local: &[i16], engine: Engine, complete: bool) -> Value {
        let root = tempfile::tempdir().unwrap();
        let reference_path = root.path().join("arbitrary-a.wav");
        let local_path = root.path().join("arbitrary-b.wav");
        wav(&reference_path, reference);
        wav(&local_path, local);
        resolve(
            Request {
                schema_version: 1,
                reference: reference_path,
                local: local_path,
                marks: vec![[3000, 4000]],
                clock: "decoded-pcm-ms".into(),
                complete,
            },
            engine,
        )
        .unwrap()
    }

    #[test]
    fn all_modes_resolve_known_audio_and_reject_late_duplicates() {
        let samples = source();
        let doubled = samples.repeat(2);
        for engine in [
            Engine::Exact,
            Engine::Acoustic,
            Engine::AcousticBoundaryOnly,
        ] {
            let result = run(&samples, &samples, engine, true);
            assert_eq!(result["predicted"], json!([[3000, 4000]]), "{result}");
            assert_eq!(run(&samples, &doubled, engine, true)["status"], "abstain");
            assert_eq!(run(&samples, &samples, engine, false)["status"], "abstain");
        }
    }

    #[test]
    fn strict_inside_rejects_replacement_and_editorial_island() {
        let samples = source();
        for span in [24000..32000, 27200..28800] {
            let mut replaced = samples.clone();
            let len = span.len();
            replaced[span].copy_from_slice(&samples[8000..8000 + len]);
            let result = run(&samples, &replaced, Engine::Acoustic, true);
            assert_eq!(result["status"], "abstain", "{result}");
            assert_eq!(result["evidence"]["knownInsideRequired"], true);
        }
        let mut replaced = samples.clone();
        replaced[24000..32000].copy_from_slice(&samples[8000..16000]);
        assert_eq!(
            run(&samples, &replaced, Engine::Acoustic, true)["status"],
            "abstain"
        );
        assert_eq!(
            run(&samples, &replaced, Engine::AcousticBoundaryOnly, true)["predicted"],
            json!([[3000, 4000]])
        );
    }

    #[test]
    fn acoustic_gain_positive_exact_abstains() {
        let samples = source();
        let local = samples.iter().map(|s| s / 2).collect::<Vec<_>>();
        assert_eq!(
            run(&samples, &local, Engine::Acoustic, true)["predicted"],
            json!([[3000, 4000]])
        );
        assert_eq!(
            run(&samples, &local, Engine::Exact, true)["status"],
            "abstain"
        );
    }

    #[test]
    fn protocol_errors_do_not_kill_persistent_worker() {
        let request = json!({"schemaVersion": 1, "reference": "unused", "local": "unused",
            "marks": [[3000,4000]], "clock": "decoded-pcm-ms", "complete": false});
        let input = format!("{{invalid}}\n{request}\n");
        let mut output = Vec::new();
        serve(io::Cursor::new(input), &mut output, Engine::Acoustic).unwrap();
        let rows = output
            .split(|&b| b == b'\n')
            .filter(|s| !s.is_empty())
            .map(|s| serde_json::from_slice::<Value>(s).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["status"], "error");
        assert_eq!(rows[1]["status"], "abstain");
    }
}
