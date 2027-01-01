#![doc = include_str!("../docs/alignment.md")]

use std::sync::OnceLock;

use thiserror::Error;

pub const SAMPLE_RATE: u64 = 8_000;
const WINDOW: usize = 1024;
const HOP: usize = 128;
const LOCAL_HOP: usize = 64;
const GRID_RATIO: f64 = HOP as f64 / LOCAL_HOP as f64;
const BANDS: usize = 16;
const BLOCK: usize = 48;
const MIN_FRAMES: usize = BLOCK * 3;
const MAX_REFERENCE: usize = 120 * 8_000;
const MAX_LOCAL: usize = 600 * 8_000;
const MIN_SIMILARITY: f64 = 0.94;
const UNIQUENESS_MARGIN: f64 = 0.025;
const MAX_FRAME_DISTANCE: f64 = 0.40;
const DETAIL_WINDOW: usize = 256;
const DETAIL_HOP: usize = 128;
const DETAIL_RADIUS: i32 = 128;
const RATES: [f64; 13] = [
    0.94, 0.95, 0.96, 0.97, 0.98, 0.99, 1.0, 1.01, 1.02, 1.03, 1.04, 1.05, 1.06,
];

#[derive(Debug, Error, PartialEq, Eq)]
pub enum Error {
    #[error("invalid alignment input: {0}")]
    Invalid(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextRequirement {
    Both,
    AtLeastOne,
    InsideOnly,
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub context: ContextRequirement,
    /// Maximum spectral comparisons and detail sample pairs. Exhaustion withholds.
    pub max_work: u64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            context: ContextRequirement::Both,
            max_work: 20_000_000,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Document {
    inside: Vec<Feature>,
    detail: Vec<f64>,
    before: Option<Vec<Feature>>,
    after: Option<Vec<Feature>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interval {
    pub start_sample: u64,
    pub end_sample: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Withheld {
    MissingInside,
    AmbiguousInside,
    InconsistentTiming,
    MissingContext,
    WorkLimit,
}

#[derive(Clone, Debug)]
pub struct Report {
    pub interval: Option<Interval>,
    pub withheld: Option<Withheld>,
    pub work: u64,
    pub inside_blocks: usize,
    pub verified_blocks: usize,
    pub matched_contexts: usize,
    pub minimum_similarity: f64,
}

#[derive(Clone, Debug)]
struct Feature([f64; BANDS]);

impl Feature {
    fn distance(&self, other: &Self) -> f64 {
        1.0 - self
            .0
            .iter()
            .zip(other.0)
            .map(|(a, b)| a * b)
            .sum::<f64>()
            .clamp(-1.0, 1.0)
    }
}

/// Retains spectral and low-pass temporal evidence. Marks need at least three feature blocks.
pub fn mark(reference: &[i16], start_sample: u64, end_sample: u64) -> Result<Document, Error> {
    if reference.len() > MAX_LOCAL
        || start_sample >= end_sample
        || end_sample > reference.len() as u64
    {
        return Err(Error::Invalid("invalid reference length or boundaries"));
    }
    let start = start_sample as usize;
    let end = end_sample as usize;
    if end - start > MAX_REFERENCE {
        return Err(Error::Invalid("marked material exceeds 120 seconds"));
    }
    let inside = features(&reference[start..end]);
    if inside.len() < MIN_FRAMES {
        return Err(Error::Invalid(
            "marked material needs at least 2.416 seconds",
        ));
    }
    let context_samples = (BLOCK - 1) * HOP + WINDOW;
    let before = start
        .checked_sub(context_samples)
        .map(|left| features(&reference[left..start]));
    let after = reference
        .get(end..end.saturating_add(context_samples))
        .map(features);
    for block in blocks(&inside) {
        if !informative(block) {
            return Err(Error::Invalid(
                "inside evidence lacks energy or temporal variation",
            ));
        }
    }
    Ok(Document {
        inside,
        detail: low_pass(&reference[start..end]),
        before,
        after,
    })
}

/// Searches all bounded local positions/rates; uncertainty yields no interval, never a fallback.
pub fn align(document: &Document, local: &[i16], options: Options) -> Result<Report, Error> {
    if local.len() > MAX_LOCAL {
        return Err(Error::Invalid("local audio exceeds 600 seconds"));
    }
    let parts = blocks(&document.inside);
    let mut report = Report {
        interval: None,
        withheld: None,
        work: 0,
        inside_blocks: parts.len(),
        verified_blocks: 0,
        matched_contexts: 0,
        minimum_similarity: 0.0,
    };
    let required = match options.context {
        ContextRequirement::Both => 2,
        ContextRequirement::AtLeastOne => 1,
        ContextRequirement::InsideOnly => 0,
    };
    let available = usize::from(document.before.is_some()) + usize::from(document.after.is_some());
    if available < required {
        return Ok(withhold(report, Withheld::MissingContext));
    }
    if options.max_work == 0 {
        return Ok(withhold(report, Withheld::WorkLimit));
    }
    let local_samples = local;
    let local: Vec<Vec<Feature>> = RATES
        .iter()
        .map(|&rate| rate_features(local, rate))
        .collect();
    let mut found = Vec::new();
    for part in &parts {
        let hit = match search(part, &local, &mut report.work, options.max_work) {
            Ok(hit) => hit,
            Err(reason) => return Ok(withhold(report, reason)),
        };
        report.minimum_similarity = if report.verified_blocks == 0 {
            1.0 - hit.distance
        } else {
            report.minimum_similarity.min(1.0 - hit.distance)
        };
        report.verified_blocks += 1;
        found.push(hit);
    }
    for i in 1..found.len() {
        if !timing_consistent(&found[i - 1], &found[i], parts[i - 1].len()) {
            return Ok(withhold(report, Withheld::InconsistentTiming));
        }
    }
    if let Err(reason) = verify_detail(
        &document.detail,
        &low_pass(local_samples),
        &parts,
        &found,
        &mut report.work,
        options.max_work,
    ) {
        return Ok(withhold(report, reason));
    }
    for (context, before) in [(&document.before, true), (&document.after, false)] {
        if report.matched_contexts >= required {
            break;
        }
        let Some(context) = context else { continue };
        let hit = match search(context, &local, &mut report.work, options.max_work) {
            Ok(hit) => hit,
            Err(Withheld::WorkLimit) => return Ok(withhold(report, Withheld::WorkLimit)),
            Err(_) => continue,
        };
        let (actual, expected) = if before {
            (
                found[0].start as f64 - hit.start as f64,
                (BLOCK - 1) as f64 + WINDOW as f64 / HOP as f64,
            )
        } else {
            let last = found.last().unwrap();
            (
                hit.start as f64 - last.start as f64,
                (parts.last().unwrap().len() - 1) as f64 + WINDOW as f64 / HOP as f64,
            )
        };
        if (expected * GRID_RATIO * 0.94 - 1.0..=expected * GRID_RATIO * 1.06 + 1.0)
            .contains(&actual)
        {
            report.matched_contexts += 1;
        }
    }
    if report.matched_contexts < required {
        return Ok(withhold(report, Withheld::MissingContext));
    }
    let first = &found[0];
    let last = found.last().unwrap();
    // Do not extend a match into unverified boundary samples.
    let start = first.start * LOCAL_HOP + (WINDOW as f64 * 1.06).ceil() as usize + HOP;
    let end = last.start * LOCAL_HOP
        + (((parts.last().unwrap().len() - 1) as f64 * last.rate * GRID_RATIO).floor() as usize)
            * LOCAL_HOP;
    if end <= start {
        return Ok(withhold(report, Withheld::InconsistentTiming));
    }
    report.interval = Some(Interval {
        start_sample: start as u64,
        end_sample: end as u64,
    });
    Ok(report)
}

fn withhold(mut report: Report, reason: Withheld) -> Report {
    report.withheld = Some(reason);
    report
}

fn blocks(inside: &[Feature]) -> Vec<&[Feature]> {
    let count = inside.len() / BLOCK;
    (0..count)
        .map(|i| {
            let start = i * inside.len() / count;
            let end = (i + 1) * inside.len() / count;
            &inside[start..end]
        })
        .collect()
}

#[derive(Clone, Copy, Debug)]
struct Hit {
    start: usize,
    rate: f64,
    distance: f64,
}

impl Hit {
    fn end_frame(&self, reference_len: usize) -> f64 {
        self.start as f64 + (reference_len - 1) as f64 * self.rate * GRID_RATIO
    }
}

fn search(
    reference: &[Feature],
    banks: &[Vec<Feature>],
    work: &mut u64,
    limit: u64,
) -> Result<Hit, Withheld> {
    let mut best: Option<Hit> = None;
    let mut candidates = Vec::new();
    let candidate_limit = 1.0 - MIN_SIMILARITY + UNIQUENESS_MARGIN;
    for start in 0..banks.iter().map(Vec::len).max().unwrap_or(0) {
        for (rate_index, rate) in RATES.into_iter().enumerate() {
            let local = &banks[rate_index];
            let last =
                start + (((reference.len() - 1) as f64 * rate * GRID_RATIO).round() as usize);
            if last >= local.len() {
                continue;
            }
            let mut distance = 0.0;
            for (i, feature) in reference.iter().enumerate() {
                if *work >= limit {
                    return Err(Withheld::WorkLimit);
                }
                *work += 1;
                let offset = (i as f64 * rate * GRID_RATIO).round() as usize;
                let d = feature.distance(&local[start + offset]);
                distance += d;
                if d > MAX_FRAME_DISTANCE || distance > candidate_limit * reference.len() as f64 {
                    distance = f64::INFINITY;
                    break;
                }
            }
            distance /= reference.len() as f64;
            if distance <= candidate_limit {
                let hit = Hit {
                    start,
                    rate,
                    distance,
                };
                if best.as_ref().is_none_or(|h| hit.distance < h.distance) {
                    best = Some(hit);
                }
                candidates.push(hit);
            }
        }
    }
    let best = best.ok_or(Withheld::MissingInside)?;
    if best.distance > 1.0 - MIN_SIMILARITY {
        return Err(Withheld::MissingInside);
    }
    // Adjacent grid placements represent one physical occurrence, not independent alternatives.
    if candidates
        .iter()
        .any(|hit| distinct_alternative(&best, hit, reference.len()))
    {
        return Err(Withheld::AmbiguousInside);
    }
    Ok(best)
}

fn distinct_alternative(best: &Hit, other: &Hit, frames: usize) -> bool {
    let distinct = other.start.abs_diff(best.start) > 4
        || (other.end_frame(frames) - best.end_frame(frames)).abs() > 4.0;
    distinct && other.distance <= (1.0 - MIN_SIMILARITY).max(best.distance + UNIQUENESS_MARGIN)
}

fn timing_consistent(previous: &Hit, next: &Hit, frames: usize) -> bool {
    let advance = next.start as f64 - previous.start as f64;
    let span = frames as f64 * GRID_RATIO;
    advance >= span * 0.94 - 1.0
        && advance <= span * 1.06 + 1.0
        && (advance - span * previous.rate).abs() <= 2.0
}

fn low_pass(samples: &[i16]) -> Vec<f64> {
    (0..samples.len())
        .map(|i| {
            [1.0, 4.0, 6.0, 4.0, 1.0]
                .iter()
                .enumerate()
                .map(|(k, weight)| {
                    weight * f64::from(samples[(i + k).saturating_sub(2).min(samples.len() - 1)])
                })
                .sum::<f64>()
                / 16.0
        })
        .collect()
}

fn detail_similarity(
    reference: &[f64],
    local: &[f64],
    start: f64,
    rate: f64,
    work: &mut u64,
    limit: u64,
) -> Result<f64, Withheld> {
    if start < 0.0 || start + (reference.len() - 1) as f64 * rate >= (local.len() - 1) as f64 {
        return Ok(-1.0);
    }
    let cost = (reference.len() / 2) as u64;
    if limit - *work < cost {
        *work = limit;
        return Err(Withheld::WorkLimit);
    }
    *work += cost;
    let (mut xy, mut xx, mut yy, mut x, mut y) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (i, &a) in reference.iter().enumerate().step_by(2) {
        let position = start + i as f64 * rate;
        let left = position as usize;
        let fraction = position - left as f64;
        let b = local[left] * (1.0 - fraction) + local[left + 1] * fraction;
        xy += a * b;
        xx += a * a;
        yy += b * b;
        x += a;
        y += b;
    }
    let n = cost as f64;
    let energy = ((xx - x * x / n) * (yy - y * y / n)).max(0.0).sqrt();
    Ok(if energy > 1e-6 {
        ((xy - x * y / n) / energy).clamp(-1.0, 1.0)
    } else {
        -1.0
    })
}

fn verify_detail(
    reference: &[f64],
    local: &[f64],
    parts: &[&[Feature]],
    hits: &[Hit],
    work: &mut u64,
    limit: u64,
) -> Result<(), Withheld> {
    let mut block = 0;
    let mut block_start = 0;
    let mut previous: Option<(usize, f64)> = None;
    // Filter-edge padding stays outside the returned interior; interior seams and the tail are checked.
    let tail = reference.len() - DETAIL_WINDOW - DETAIL_HOP;
    for position in (DETAIL_HOP..tail)
        .step_by(DETAIL_HOP)
        .chain(std::iter::once(tail))
    {
        while block + 1 < hits.len() && position >= block_start + parts[block].len() * HOP {
            block_start += parts[block].len() * HOP;
            block += 1;
        }
        let hit = hits[block];
        let path_rate = if block + 1 < hits.len() {
            (hits[block + 1].start - hit.start) as f64 * LOCAL_HOP as f64
                / (parts[block].len() * HOP) as f64
        } else {
            hit.rate
        };
        let predicted =
            (hit.start * LOCAL_HOP) as f64 + (position - block_start) as f64 * path_rate;
        let rate = hit.rate;
        let window = &reference[position..position + DETAIL_WINDOW];
        let mut best = (-1.0, predicted);
        for offset in (-DETAIL_RADIUS..=DETAIL_RADIUS).step_by(2) {
            // Correlation is capped at one; strict selection keeps the first perfect phase.
            if best.0 == 1.0 {
                break;
            }
            let start = predicted + f64::from(offset);
            let similarity = detail_similarity(window, local, start, rate, work, limit)?;
            if similarity > best.0 {
                best = (similarity, start);
            }
        }
        let coarse = best.1;
        for offset in -7..=7 {
            if best.0 == 1.0 {
                break;
            }
            let start = coarse + f64::from(offset) / 4.0;
            let similarity = detail_similarity(window, local, start, rate, work, limit)?;
            if similarity > best.0 {
                best = (similarity, start);
            }
        }
        let center = best.1 + (DETAIL_WINDOW / 2) as f64 * rate;
        for delta in -5..=5 {
            if best.0 == 1.0 {
                break;
            }
            let refined_rate = rate + f64::from(delta) * 0.002;
            if !(0.94..=1.06).contains(&refined_rate) {
                continue;
            }
            for phase in -2..=2 {
                if best.0 == 1.0 {
                    break;
                }
                let start =
                    center - (DETAIL_WINDOW / 2) as f64 * refined_rate + f64::from(phase) / 4.0;
                let similarity =
                    detail_similarity(window, local, start, refined_rate, work, limit)?;
                if similarity > best.0 {
                    best = (similarity, start);
                }
            }
        }
        if best.0 < MIN_SIMILARITY {
            return Err(Withheld::MissingInside);
        }
        if let Some((last_position, last_start)) = previous {
            let advance = best.1 - last_start;
            let span = (position - last_position) as f64;
            if !(span * 0.94 - 2.0..=span * 1.06 + 2.0).contains(&advance) {
                return Err(Withheld::InconsistentTiming);
            }
        }
        previous = Some((position, best.1));
    }
    Ok(())
}

fn informative(features: &[Feature]) -> bool {
    features
        .iter()
        .all(|f| f.0.iter().map(|v| v * v).sum::<f64>() > 0.99)
        && features
            .windows(2)
            .map(|w| w[0].distance(&w[1]))
            .sum::<f64>()
            / (features.len() - 1) as f64
            > 0.004
}

fn features(samples: &[i16]) -> Vec<Feature> {
    samples.windows(WINDOW).step_by(HOP).map(extract).collect()
}

fn rate_features(samples: &[i16], rate: f64) -> Vec<Feature> {
    let support = ((WINDOW - 1) as f64 * rate).ceil() as usize + 1;
    if samples.len() < support {
        return Vec::new();
    }
    (0..=samples.len() - support)
        .step_by(LOCAL_HOP)
        .map(|start| {
            let mut window = [0i16; WINDOW];
            for (i, sample) in window.iter_mut().enumerate() {
                let position = i as f64 * rate;
                let left = position as usize;
                let fraction = position - left as f64;
                *sample = (f64::from(samples[start + left]) * (1.0 - fraction)
                    + f64::from(samples[(start + left + 1).min(samples.len() - 1)]) * fraction)
                    as i16;
            }
            extract(&window)
        })
        .collect()
}

fn extract(samples: &[i16]) -> Feature {
    const SIZE: usize = WINDOW;
    let mut re = [0.0; SIZE];
    let mut im = [0.0; SIZE];
    static HANN: OnceLock<[f64; SIZE]> = OnceLock::new();
    let hann = HANN.get_or_init(|| {
        std::array::from_fn(|i| {
            0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / (SIZE - 1) as f64).cos()
        })
    });
    for (i, sample) in samples.iter().enumerate() {
        re[i] = f64::from(*sample) * hann[i];
    }
    let mut j = 0;
    for i in 1..SIZE {
        let mut bit = SIZE >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
        }
    }
    let mut size = 2;
    while size <= SIZE {
        let angle = -std::f64::consts::TAU / size as f64;
        let (wi, wr) = angle.sin_cos();
        for start in (0..SIZE).step_by(size) {
            let (mut ur, mut ui) = (1.0, 0.0);
            for k in 0..size / 2 {
                let a = start + k;
                let b = a + size / 2;
                let tr = ur * re[b] - ui * im[b];
                let ti = ur * im[b] + ui * re[b];
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
                (ur, ui) = (ur * wr - ui * wi, ur * wi + ui * wr);
            }
        }
        size *= 2;
    }
    let mut values = [0.0; BANDS];
    for (band, value) in values.iter_mut().enumerate() {
        let low = 2 + band * (SIZE / 4 - 2) / BANDS;
        let high = 2 + (band + 1) * (SIZE / 4 - 2) / BANDS;
        let energy = (low..high)
            .map(|k| re[k] * re[k] + im[k] * im[k])
            .sum::<f64>();
        *value = (1.0 + energy).ln();
    }
    let mean = values.iter().sum::<f64>() / BANDS as f64;
    for value in &mut values {
        *value -= mean;
    }
    // Smooth spectral tilt from interpolation is not evidence of different content.
    for degree in 1..=2 {
        let basis: [f64; BANDS] = std::array::from_fn(|i| {
            let x = i as f64 - (BANDS - 1) as f64 / 2.0;
            if degree == 1 {
                x
            } else {
                x * x - (BANDS * BANDS - 1) as f64 / 12.0
            }
        });
        let scale = values.iter().zip(basis).map(|(v, b)| v * b).sum::<f64>()
            / basis.iter().map(|b| b * b).sum::<f64>();
        for (value, b) in values.iter_mut().zip(basis) {
            *value -= scale * b;
        }
    }
    let norm = values.iter().map(|v| v * v).sum::<f64>().sqrt();
    if norm > 1e-6 {
        for value in &mut values {
            *value /= norm;
        }
    }
    Feature(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uniqueness_includes_rate_alias_endpoints_and_all_passing_occurrences() {
        let best = Hit {
            start: 100,
            rate: 1.0,
            distance: 0.001,
        };
        let alias = Hit {
            start: 100,
            rate: 1.06,
            distance: 0.03,
        };
        assert!(distinct_alternative(&best, &alias, 48));
        assert!(distinct_alternative(&best, &Hit { start: 105, ..best }, 48));
        assert!(!distinct_alternative(
            &best,
            &Hit { rate: 1.01, ..best },
            48
        ));
        assert!(!distinct_alternative(
            &best,
            &Hit {
                distance: 0.09,
                ..alias
            },
            48
        ));
    }

    #[test]
    fn exhaustion_after_a_perfect_candidate_still_withholds() {
        let mut band = [0.0; BANDS];
        band[0] = 1.0;
        let reference = vec![Feature(band); 48];
        let banks = vec![vec![Feature(band); 120]; RATES.len()];
        let mut work = 0;
        assert!(matches!(
            search(&reference, &banks, &mut work, 48),
            Err(Withheld::WorkLimit)
        ));
        assert_eq!(work, 48);
    }

    #[test]
    fn perfect_detail_windows_preserve_first_phase_and_budget() {
        let reference: Vec<f64> = [1.0, 0.0, -1.0, 0.0]
            .into_iter()
            .cycle()
            .take(768)
            .collect();
        let local: Vec<f64> = reference.iter().copied().cycle().take(1024).collect();
        let features = vec![Feature([0.0; BANDS]); BLOCK];
        let parts = [features.as_slice()];
        let hit = Hit {
            start: 0,
            rate: 1.0,
            distance: 0.0,
        };
        let mut work = 0;
        assert_eq!(
            verify_detail(&reference, &local, &parts, &[hit], &mut work, 384),
            Ok(())
        );
        assert_eq!(work, 384);
        work = 0;
        assert_eq!(
            verify_detail(&reference, &local, &parts, &[hit], &mut work, 383),
            Err(Withheld::WorkLimit)
        );
        assert_eq!(work, 383);

        let mut altered = local.clone();
        altered[384..].fill(0.0);
        work = 0;
        assert_eq!(
            verify_detail(&reference, &altered, &parts, &[hit], &mut work, 100_000),
            Err(Withheld::MissingInside)
        );

        // Equal-score later phases must not repair a discontinuous first-best chain.
        let hits = [hit, Hit { start: 8, ..hit }];
        let short_parts = [&features[..2], &features[..2]];
        work = 0;
        assert_eq!(
            verify_detail(&reference, &local, &short_parts, &hits, &mut work, 100_000),
            Err(Withheld::InconsistentTiming)
        );
    }

    #[test]
    fn chain_requires_selected_rate_agreement_not_just_global_bounds() {
        let previous = Hit {
            start: 100,
            rate: 0.94,
            distance: 0.0,
        };
        let next = Hit {
            start: 202,
            rate: 1.06,
            distance: 0.0,
        };
        assert!(!timing_consistent(&previous, &next, 48));
        assert!(timing_consistent(
            &previous,
            &Hit { start: 190, ..next },
            48
        ));
        assert!(!timing_consistent(
            &previous,
            &Hit { start: 100, ..next },
            48
        ));
    }
}
