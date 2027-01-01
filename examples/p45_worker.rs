use std::{
    fs,
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
    time::Instant,
};

use clap::{Parser, ValueEnum};
use serde::Deserialize;
use serde_json::{Value, json};
use soundskip::{acoustic, alignment, variants};

type Failure = Box<dyn std::error::Error>;
const MAX_LINE: usize = 1024 * 1024;
const BLOCK: usize = 32_768;

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Engine {
    Variants,
    Alignment,
}

#[derive(Parser)]
struct Args {
    #[arg(long, value_enum)]
    engine: Engine,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Reference {
    path: PathBuf,
    start_sample: u64,
    end_sample: u64,
    source_id: String,
    variant_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Label {
    source_id: String,
    label: Vote,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Vote {
    Sponsor,
    Editorial,
    Abstain,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Break {
    break_id: String,
    references: Vec<Reference>,
    labels: Vec<Label>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Context {
    Both,
    AtLeastOne,
    InsideOnly,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    schema_version: u32,
    clock: String,
    breaks: Vec<Break>,
    local: PathBuf,
    complete: bool,
    context: Context,
    max_work: u64,
}

fn empty(status: &str, reason: impl ToString) -> Value {
    json!({"status": status, "predicted": [], "reason": reason.to_string()})
}

fn wav(path: &Path, mut consume: impl FnMut(&[i16]) -> Result<(), Failure>) -> Result<(), Failure> {
    let mut reader = hound::WavReader::open(path)?;
    let spec = reader.spec();
    if spec.channels != 1
        || spec.sample_rate != 8000
        || spec.bits_per_sample != 16
        || spec.sample_format != hound::SampleFormat::Int
        || reader.duration() > 86400 * 8000
    {
        return Err("expected signed i16 mono 8 kHz WAV, at most 24 hours".into());
    }
    let mut block = Vec::with_capacity(BLOCK);
    for sample in reader.samples::<i16>() {
        block.push(sample?);
        if block.len() == BLOCK {
            consume(&block)?;
            block.clear();
        }
    }
    if !block.is_empty() {
        consume(&block)?;
    }
    Ok(())
}

fn samples(path: &Path) -> Result<Vec<i16>, Failure> {
    let mut result = Vec::new();
    wav(path, |block| {
        result.extend_from_slice(block);
        Ok(())
    })?;
    Ok(result)
}

fn variants(request: &Request) -> Result<Value, Failure> {
    let mut breaks = Vec::new();
    for item in &request.breaks {
        let mut references = Vec::new();
        for reference in &item.references {
            let mut marker = variants::ReferenceMarker::new(
                &reference.source_id,
                &reference.variant_id,
                reference.start_sample,
                reference.end_sample,
            )?;
            let mut fp = acoustic::Fingerprinter::new();
            wav(&reference.path, |block| {
                marker.push(&fp.push(block)?)?;
                Ok(())
            })?;
            marker.push(&fp.finish())?;
            references.push(marker.finish()?);
        }
        let labels = item
            .labels
            .iter()
            .map(|label| variants::CommunityLabel {
                source_id: label.source_id.clone(),
                label: match label.label {
                    Vote::Sponsor => variants::Label::Sponsor,
                    Vote::Editorial => variants::Label::Editorial,
                    Vote::Abstain => variants::Label::Abstain,
                },
            })
            .collect();
        breaks.push(variants::BreakProfile::new(
            &item.break_id,
            references,
            labels,
        )?);
    }
    let profile = variants::Profile::new(breaks)?;
    let mut scanner = profile.scanner()?;
    let mut fp = acoustic::Fingerprinter::new();
    wav(&request.local, |block| {
        scanner.push(&fp.push(block)?)?;
        Ok(())
    })?;
    scanner.push(&fp.finish())?;
    let verification = scanner.finish()?;
    let mut predicted = Vec::new();
    let mut evidence = Vec::new();
    for decision in verification.decisions {
        if decision.level == variants::Level::StrongCandidate {
            if let Some(candidate) = &decision.candidate {
                predicted.push([
                    candidate.interval.start_sample,
                    candidate.interval.end_sample,
                ]);
            }
        }
        evidence.push(
            json!({"breakId": decision.break_id, "level": format!("{:?}", decision.level),
            "reasons": decision.reasons.iter().map(|r| format!("{r:?}")).collect::<Vec<_>>(),
            "candidate": decision.candidate.as_ref().map(|c| json!({
                "interval": [c.interval.start_sample, c.interval.end_sample],
                "variants": c.matched_variant_ids})),
            "independentSponsorSources": decision.community.independent_sponsor_sources,
            "editorialSources": decision.community.editorial_sources,
            "conflictingSources": decision.community.conflicting_sources,
            "duplicateLabels": decision.community.duplicate_labels,
            "references": decision.local.iter().map(|r| json!({
                "variantId": r.variant_id, "withheld": format!("{:?}", r.acoustic.withheld),
                "gap": format!("{:?}", r.acoustic.gap),
                "interval": r.acoustic.interval.as_ref().map(|i| [i.start_sample, i.end_sample])})).collect::<Vec<_>>() }),
        );
    }
    predicted.sort_unstable();
    Ok(
        json!({"status": if predicted.is_empty() { "abstain" } else { "resolved" },
        "predicted": predicted, "evidence": evidence,
        "candidateSemantics": "strong local profile evidence; never skip authorization"}),
    )
}

fn alignment(request: &Request) -> Result<Value, Failure> {
    let local = samples(&request.local)?;
    let context = match request.context {
        Context::Both => alignment::ContextRequirement::Both,
        Context::AtLeastOne => alignment::ContextRequirement::AtLeastOne,
        Context::InsideOnly => alignment::ContextRequirement::InsideOnly,
    };
    let mut predicted = Vec::new();
    let mut evidence = Vec::new();
    let mut work = 0_u64;
    let mut work_limited = false;
    for item in &request.breaks {
        let mut intervals = Vec::new();
        let mut reports = Vec::new();
        for reference in &item.references {
            let pcm = samples(&reference.path)?;
            let doc = alignment::mark(&pcm, reference.start_sample, reference.end_sample)?;
            let report = alignment::align(
                &doc,
                &local,
                alignment::Options {
                    context,
                    max_work: request.max_work.saturating_sub(work),
                },
            )?;
            work = work.saturating_add(report.work);
            work_limited |= report.withheld == Some(alignment::Withheld::WorkLimit);
            if let Some(interval) = report.interval {
                intervals.push([interval.start_sample, interval.end_sample]);
            }
            reports.push(json!({"variantId": reference.variant_id,
                "withheld": format!("{:?}", report.withheld), "work": report.work,
                "insideBlocks": report.inside_blocks, "verifiedBlocks": report.verified_blocks,
                "matchedContexts": report.matched_contexts,
                "minimumSimilarity": report.minimum_similarity}));
        }
        intervals.sort_unstable();
        intervals.dedup();
        let conflicting = intervals.len() > 1;
        if intervals.len() == 1 {
            predicted.push(intervals[0]);
        }
        evidence.push(
            json!({"breakId": item.break_id, "conflictingIntervals": conflicting,
                             "references": reports}),
        );
    }
    predicted.sort_unstable();
    if work_limited || predicted.windows(2).any(|pair| pair[0][1] > pair[1][0]) {
        predicted.clear();
    }
    Ok(
        json!({"status": if predicted.is_empty() { "abstain" } else { "resolved" },
        "predicted": predicted, "evidence": evidence, "work": work,
        "candidateSemantics": "approximate acoustic interior; labels not evaluated; never skip authorization"}),
    )
}

fn resolve(request: Request, engine: Engine) -> Result<Value, Failure> {
    if request.schema_version != 45
        || request.clock != "decoded-pcm-samples"
        || request.breaks.is_empty()
        || request.breaks.len() > 16
        || request.breaks.iter().any(|b| {
            b.references.is_empty()
                || b.references.len() > 32
                || b.labels.len() > 128
                || b.references
                    .iter()
                    .any(|r| r.start_sample >= r.end_sample || r.end_sample > 86400 * 8000)
        })
        || request
            .breaks
            .iter()
            .map(|b| b.references.len())
            .sum::<usize>()
            > 32
    {
        return Ok(empty("error", "invalid local P4.5 request"));
    }
    if !request.complete {
        return Ok(empty("abstain", "incomplete listener; not finalized"));
    }
    match engine {
        Engine::Variants => variants(&request),
        Engine::Alignment => alignment(&request),
    }
}

fn cpu_ticks() -> Option<u64> {
    let stat = fs::read_to_string("/proc/self/stat").ok()?;
    let fields: Vec<_> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    Some(fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?)
}

fn peak_rss() -> Option<u64> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|line| line.starts_with("VmHWM:"))?;
    Some(line.split_whitespace().nth(1)?.parse::<u64>().ok()? * 1024)
}

fn serve(mut input: impl BufRead, mut output: impl Write, engine: Engine) -> Result<(), Failure> {
    let hz = std::process::Command::new("getconf")
        .arg("CLK_TCK")
        .output()
        .ok()
        .filter(|result| result.status.success())
        .and_then(|result| String::from_utf8(result.stdout).ok())
        .and_then(|text| text.trim().parse::<u64>().ok())
        .filter(|hz| *hz > 0);
    loop {
        let mut line = Vec::new();
        let mut oversized = false;
        loop {
            let available = input.fill_buf()?;
            if available.is_empty() {
                break;
            }
            let count = available
                .iter()
                .position(|&b| b == b'\n')
                .map_or(available.len(), |i| i + 1);
            if !oversized && line.len() + count <= MAX_LINE {
                line.extend_from_slice(&available[..count]);
            } else {
                oversized = true;
            }
            let ended = available[count - 1] == b'\n';
            input.consume(count);
            if ended {
                break;
            }
        }
        if line.is_empty() && !oversized {
            break;
        }
        let started = Instant::now();
        let ticks = cpu_ticks();
        let mut result = if oversized {
            empty("error", "request exceeds 1 MiB")
        } else {
            match serde_json::from_slice::<Request>(&line) {
                Ok(request) => resolve(request, engine).unwrap_or_else(|error| {
                    let reason = if let Some(error) = error.downcast_ref::<alignment::Error>() {
                        error.to_string()
                    } else if let Some(error) = error.downcast_ref::<variants::Error>() {
                        error.to_string()
                    } else {
                        "local PCM rejected input".to_string()
                    };
                    empty("error", reason)
                }),
                Err(_) => empty("error", "invalid request JSON"),
            }
        };
        result["workerWallMs"] = json!(started.elapsed().as_secs_f64() * 1000.0);
        result["workerCpuMs"] = json!(
            ticks
                .zip(cpu_ticks())
                .zip(hz)
                .map(|((before, after), hz)| (after - before) as f64 * 1000.0 / hz as f64)
        );
        result["workerPeakRssBytes"] = json!(peak_rss());
        result["engine"] = json!(match engine {
            Engine::Variants => "variants",
            Engine::Alignment => "alignment",
        });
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

    #[test]
    fn protocol_errors_and_incomplete_inputs_are_nonfatal() {
        let request = json!({"schemaVersion": 45, "clock": "decoded-pcm-samples", "breaks": [{
            "breakId": "b", "references": [{"path": "not-opened", "startSample": 24000,
            "endSample": 56000, "sourceId": "r", "variantId": "v"}], "labels": []}],
            "local": "not-opened", "complete": false, "context": "both", "maxWork": 10});
        for engine in [Engine::Variants, Engine::Alignment] {
            let input = format!("{{bad}}\n{request}\n");
            let mut output = Vec::new();
            serve(io::Cursor::new(input), &mut output, engine).unwrap();
            let rows: Vec<Value> = String::from_utf8(output)
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            assert_eq!(rows[0]["status"], "error");
            assert_eq!(rows[1]["status"], "abstain");
            assert_eq!(rows[1]["predicted"], json!([]));
        }
    }

    #[test]
    fn oversized_line_does_not_poison_next_request() {
        let input = format!("{}\n{{}}\n", " ".repeat(MAX_LINE + 1));
        let mut output = Vec::new();
        serve(io::Cursor::new(input), &mut output, Engine::Variants).unwrap();
        assert_eq!(String::from_utf8(output).unwrap().lines().count(), 2);
    }
}
