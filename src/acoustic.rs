#![doc = include_str!("../docs/acoustic.md")]

use std::{collections::VecDeque, sync::OnceLock};

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const SAMPLE_RATE: u32 = 8_000;
pub const HOP_SAMPLES: u64 = 64;
pub const WINDOW_SAMPLES: u64 = 512;
pub const ALGORITHM: &str = "soundskip-local-spectral-v1";
const BANDS: usize = 16;
const ANCHOR_FRAMES: usize = 250;
const MAX_FRAMES: usize = 15_000;
const MAX_JSON: usize = 2_000_000;
const EXCLUSION: u64 = 4;

#[derive(Debug, Error)]
pub enum Error {
    #[error("invalid local acoustic data: {0}")]
    Invalid(&'static str),
    #[error("acoustic JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("acoustic sample clock overflow")]
    Overflow,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Feature {
    bands: [i8; BANDS],
}

impl Feature {
    fn valid(&self) -> bool {
        let norm: i32 = self.bands.iter().map(|&v| i32::from(v).pow(2)).sum();
        let sum: i32 = self.bands.iter().map(|&v| i32::from(v)).sum();
        norm == 0
            || ((15_500..=16_800).contains(&norm)
                && sum.abs() <= 8
                && !self.bands.contains(&i8::MIN))
    }

    fn similarity(&self, other: &Self) -> f64 {
        // Sixteen i8 products sum to at most 262144, exactly in i32 and f64.
        let (mut dot, mut a, mut b) = (0_i32, 0_i32, 0_i32);
        for (&x, y) in self.bands.iter().zip(other.bands) {
            let (x, y) = (i32::from(x), i32::from(y));
            dot += x * y;
            a += x * x;
            b += y * y;
        }
        if a == 0 || b == 0 {
            -1.0
        } else {
            let dot = if dot == 0 {
                // Disjoint negative bands can produce a negative-zero float sum.
                self.bands
                    .iter()
                    .zip(other.bands)
                    .map(|(&x, y)| f64::from(x) * f64::from(y))
                    .sum()
            } else {
                f64::from(dot)
            };
            dot / (f64::from(a) * f64::from(b)).sqrt()
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(try_from = "ChunkData")]
pub struct FingerprintChunk {
    algorithm: String,
    clock: Clock,
    first_frame: u64,
    features: Vec<Feature>,
    /// Present only on the terminal chunk; includes the unanalysed tail.
    total_samples: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChunkData {
    algorithm: String,
    clock: Clock,
    first_frame: u64,
    features: Vec<Feature>,
    total_samples: Option<u64>,
}

impl TryFrom<ChunkData> for FingerprintChunk {
    type Error = Error;

    fn try_from(data: ChunkData) -> Result<Self, Error> {
        let chunk = Self {
            algorithm: data.algorithm,
            clock: data.clock,
            first_frame: data.first_frame,
            features: data.features,
            total_samples: data.total_samples,
        };
        chunk.validate()?;
        Ok(chunk)
    }
}

impl FingerprintChunk {
    pub fn from_json(json: &str) -> Result<Self, Error> {
        if json.len() > MAX_JSON {
            return Err(Error::Invalid("chunk too large"));
        }
        let chunk: Self = serde_json::from_str(json)?;
        chunk.validate()?;
        Ok(chunk)
    }

    pub fn to_json(&self) -> Result<String, Error> {
        self.validate()?;
        Ok(serde_json::to_string(self)?)
    }

    pub fn frame_count(&self) -> usize {
        self.features.len()
    }

    pub fn first_frame(&self) -> u64 {
        self.first_frame
    }

    pub fn clock(&self) -> Clock {
        self.clock
    }

    /// None denotes an intermediate chunk; Some includes the complete decoded sample count.
    pub fn total_samples(&self) -> Option<u64> {
        self.total_samples
    }

    fn validate(&self) -> Result<(), Error> {
        if self.algorithm != ALGORITHM
            || self.clock != Clock::DecodedMonoPcm8000Hz
            || self.features.len() > MAX_FRAMES
            || self.features.iter().any(|f| !f.valid())
        {
            return Err(Error::Invalid("invalid chunk algorithm, size or feature"));
        }
        let end = self
            .first_frame
            .checked_add(self.features.len() as u64)
            .ok_or(Error::Overflow)?;
        if let Some(total) = self.total_samples {
            let frames = frames_for_samples(total);
            if frames != end {
                return Err(Error::Invalid(
                    "terminal sample count disagrees with frames",
                ));
            }
        }
        Ok(())
    }
}

fn frames_for_samples(samples: u64) -> u64 {
    if samples < WINDOW_SAMPLES {
        0
    } else {
        (samples - WINDOW_SAMPLES) / HOP_SAMPLES + 1
    }
}

/// Retains at most one analysis window. Drain returned chunks to disk or a scanner.
pub struct Fingerprinter {
    pending: VecDeque<i16>,
    samples: u64,
    frames: u64,
}

impl Default for Fingerprinter {
    fn default() -> Self {
        Self::new()
    }
}
impl Fingerprinter {
    pub fn new() -> Self {
        Self {
            pending: VecDeque::with_capacity(512),
            samples: 0,
            frames: 0,
        }
    }

    /// Input blocks are bounded to keep both the output allocation and caller backpressure explicit.
    pub fn push(&mut self, samples: &[i16]) -> Result<FingerprintChunk, Error> {
        if samples.len() > 64 * 4096 {
            return Err(Error::Invalid("PCM block exceeds 262144 samples"));
        }
        let total = self
            .samples
            .checked_add(samples.len() as u64)
            .ok_or(Error::Overflow)?;
        let first_frame = self.frames;
        let mut features = Vec::new();
        for &sample in samples {
            self.pending.push_back(sample);
            if self.pending.len() == 512 {
                features.push(extract(self.pending.make_contiguous()));
                self.pending.drain(..64);
                self.frames += 1;
            }
        }
        self.samples = total;
        Ok(FingerprintChunk {
            algorithm: ALGORITHM.into(),
            clock: Clock::DecodedMonoPcm8000Hz,
            first_frame,
            features,
            total_samples: None,
        })
    }

    pub fn finish(self) -> FingerprintChunk {
        FingerprintChunk {
            algorithm: ALGORITHM.into(),
            clock: Clock::DecodedMonoPcm8000Hz,
            first_frame: self.frames,
            features: Vec::new(),
            total_samples: Some(self.samples),
        }
    }
}

fn extract(samples: &[i16]) -> Feature {
    let mut re = [0.0_f64; 512];
    let mean = samples.iter().map(|&v| f64::from(v)).sum::<f64>() / 512.0;
    let energy = samples
        .iter()
        .map(|&v| (f64::from(v) - mean).powi(2))
        .sum::<f64>()
        / 512.0;
    if energy < 32.0_f64.powi(2) {
        return Feature { bands: [0; BANDS] };
    }
    static WINDOW: OnceLock<[f64; 512]> = OnceLock::new();
    let window = WINDOW.get_or_init(|| {
        std::array::from_fn(|i| 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / 511.0).cos())
    });
    for (i, &sample) in samples.iter().enumerate() {
        re[i] = (f64::from(sample) - mean) * window[i];
    }
    spectrum(re)
}

fn spectrum(mut re: [f64; 512]) -> Feature {
    let mut im = [0.0_f64; 512];
    let mut j = 0;
    for i in 1..512 {
        let mut bit = 256;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= 512 {
        let angle = -std::f64::consts::TAU / len as f64;
        let (wi, wr) = angle.sin_cos();
        for start in (0..512).step_by(len) {
            let (mut ar, mut ai) = (1.0, 0.0);
            for k in 0..len / 2 {
                let a = start + k;
                let b = a + len / 2;
                let tr = ar * re[b] - ai * im[b];
                let ti = ar * im[b] + ai * re[b];
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
                (ar, ai) = (ar * wr - ai * wi, ar * wi + ai * wr);
            }
        }
        len *= 2;
    }
    let mut values = [0.0_f64; BANDS];
    for (band, value) in values.iter_mut().enumerate() {
        let lo = 6 + band * 13;
        *value = (re[lo..lo + 13]
            .iter()
            .zip(&im[lo..lo + 13])
            .map(|(r, i)| r * r + i * i)
            .sum::<f64>()
            + 1e-12)
            .ln();
    }
    let mean = values.iter().sum::<f64>() / BANDS as f64;
    let norm = values
        .iter()
        .map(|v| (v - mean).powi(2))
        .sum::<f64>()
        .sqrt();
    if norm < 0.1 {
        return Feature { bands: [0; BANDS] };
    }
    Feature {
        bands: values.map(|v| ((v - mean) / norm * 127.0).round() as i8),
    }
}

/// An in-memory convenience for marking; streaming listeners do not need this index.
#[derive(Default)]
pub struct FingerprintIndex {
    features: Vec<Feature>,
    total_samples: Option<u64>,
}

impl FingerprintIndex {
    pub fn from_samples(samples: &[i16]) -> Result<Self, Error> {
        let mut fp = Fingerprinter::new();
        let mut index = Self::default();
        for block in samples.chunks(262_144) {
            index.push(fp.push(block)?)?;
        }
        index.push(fp.finish())?;
        Ok(index)
    }

    pub fn push(&mut self, chunk: FingerprintChunk) -> Result<(), Error> {
        chunk.validate()?;
        if self.total_samples.is_some() || chunk.first_frame != self.features.len() as u64 {
            return Err(Error::Invalid("noncontiguous or already complete index"));
        }
        self.total_samples = chunk.total_samples;
        self.features.extend(chunk.features);
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Anchor {
    features: Vec<Feature>,
}

impl Anchor {
    fn validate(&self) -> Result<(), Error> {
        if self.features.len() < 32
            || self.features.len() > MAX_FRAMES
            || self
                .features
                .iter()
                .any(|f| !f.valid() || f.bands == [0; BANDS])
        {
            return Err(Error::Invalid("uninformative or oversized anchor"));
        }
        let variation = self
            .features
            .windows(2)
            .map(|w| 1.0 - w[0].similarity(&w[1]))
            .sum::<f64>()
            / (self.features.len() - 1) as f64;
        if variation < 0.002 {
            return Err(Error::Invalid("anchor lacks temporal variation"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnchorDocument {
    algorithm: String,
    before: Anchor,
    after: Anchor,
    before_to_start: u64,
    after_to_end: u64,
    inside: Option<Anchor>,
    inside_from_start: u64,
    marked_gap_samples: u64,
}

impl AnchorDocument {
    pub fn from_json(json: &str) -> Result<Self, Error> {
        if json.len() > MAX_JSON {
            return Err(Error::Invalid("document too large"));
        }
        let doc: Self = serde_json::from_str(json)?;
        doc.validate()?;
        Ok(doc)
    }
    pub fn to_json(&self) -> Result<String, Error> {
        self.validate()?;
        Ok(serde_json::to_string(self)?)
    }

    fn validate(&self) -> Result<(), Error> {
        if self.algorithm != ALGORITHM
            || self.before.features.len() != ANCHOR_FRAMES
            || self.after.features.len() != ANCHOR_FRAMES
        {
            return Err(Error::Invalid("unsupported anchor algorithm or size"));
        }
        self.before.validate()?;
        self.after.validate()?;
        let span = (ANCHOR_FRAMES as u64 - 1) * HOP_SAMPLES + WINDOW_SAMPLES;
        if !(span..span + HOP_SAMPLES).contains(&self.before_to_start)
            || self.after_to_end >= HOP_SAMPLES
            || self.inside_from_start >= HOP_SAMPLES
            || self.marked_gap_samples == 0
        {
            return Err(Error::Invalid("invalid boundary offsets or gap"));
        }
        if let Some(inside) = &self.inside {
            inside.validate()?;
            let span = (inside.features.len() as u64 - 1) * HOP_SAMPLES
                + WINDOW_SAMPLES
                + self.inside_from_start;
            if self.marked_gap_samples < span || self.marked_gap_samples - span >= HOP_SAMPLES {
                return Err(Error::Invalid("inside evidence does not cover marked gap"));
            }
        } else if self.inside_from_start != 0 {
            return Err(Error::Invalid("offset without inside evidence"));
        }
        Ok(())
    }
}

/// Marks sample-clock boundaries using disjoint outside context and optional whole-gap evidence.
pub fn mark(
    index: &FingerprintIndex,
    start: u64,
    end: u64,
    include_inside: bool,
) -> Result<AnchorDocument, Error> {
    let total = index
        .total_samples
        .ok_or(Error::Invalid("index is incomplete"))?;
    let span = (ANCHOR_FRAMES as u64 - 1) * HOP_SAMPLES + WINDOW_SAMPLES;
    if start < span || end <= start || end > total {
        return Err(Error::Invalid(
            "invalid mark or insufficient preceding context",
        ));
    }
    let left = (start - span) / HOP_SAMPLES;
    let right = end.div_ceil(HOP_SAMPLES);
    let get = |first: u64, count: usize| -> Result<Anchor, Error> {
        let first = usize::try_from(first).map_err(|_| Error::Overflow)?;
        let end = first.checked_add(count).ok_or(Error::Overflow)?;
        let features = index
            .features
            .get(first..end)
            .ok_or(Error::Invalid("insufficient context"))?
            .to_vec();
        let anchor = Anchor { features };
        anchor.validate()?;
        Ok(anchor)
    };
    let inside_first = start.div_ceil(HOP_SAMPLES);
    let inside_start = inside_first
        .checked_mul(HOP_SAMPLES)
        .ok_or(Error::Overflow)?;
    let inside = if include_inside {
        let available = end
            .checked_sub(inside_start)
            .ok_or(Error::Invalid("gap too short"))?;
        let count = frames_for_samples(available);
        if count > MAX_FRAMES as u64 {
            return Err(Error::Invalid("inside evidence exceeds 120 seconds"));
        }
        Some(get(inside_first, count as usize)?)
    } else {
        None
    };
    let doc = AnchorDocument {
        algorithm: ALGORITHM.into(),
        before: get(left, ANCHOR_FRAMES)?,
        after: get(right, ANCHOR_FRAMES)?,
        before_to_start: start - left * HOP_SAMPLES,
        after_to_end: right * HOP_SAMPLES - end,
        inside,
        inside_from_start: if include_inside {
            inside_start - start
        } else {
            0
        },
        marked_gap_samples: end - start,
    };
    doc.validate()?;
    Ok(doc)
}

/// Captures only the requested mark's context while scanning an arbitrarily long source.
pub struct Marker {
    start: u64,
    end: u64,
    left: u64,
    right: u64,
    inside_first: u64,
    inside_count: usize,
    before: Vec<Feature>,
    after: Vec<Feature>,
    inside: Option<Vec<Feature>>,
    next_frame: u64,
    total_samples: Option<u64>,
    failed: bool,
}

impl Marker {
    pub fn new(start: u64, end: u64, include_inside: bool) -> Result<Self, Error> {
        let span = (ANCHOR_FRAMES as u64 - 1) * HOP_SAMPLES + WINDOW_SAMPLES;
        if start < span || end <= start {
            return Err(Error::Invalid(
                "invalid mark or insufficient preceding context",
            ));
        }
        let inside_first = start.div_ceil(HOP_SAMPLES);
        let inside_start = inside_first
            .checked_mul(HOP_SAMPLES)
            .ok_or(Error::Overflow)?;
        let inside_count = if include_inside {
            let available = end
                .checked_sub(inside_start)
                .ok_or(Error::Invalid("gap too short"))?;
            let count = frames_for_samples(available);
            if !(32..=MAX_FRAMES as u64).contains(&count) {
                return Err(Error::Invalid("inside evidence needs 32..15000 frames"));
            }
            count as usize
        } else {
            0
        };
        Ok(Self {
            start,
            end,
            left: (start - span) / HOP_SAMPLES,
            right: end.div_ceil(HOP_SAMPLES),
            inside_first,
            inside_count,
            before: Vec::with_capacity(ANCHOR_FRAMES),
            after: Vec::with_capacity(ANCHOR_FRAMES),
            inside: include_inside.then(|| Vec::with_capacity(inside_count)),
            next_frame: 0,
            total_samples: None,
            failed: false,
        })
    }

    pub fn push(&mut self, chunk: &FingerprintChunk) -> Result<(), Error> {
        let result = self.push_validated(chunk);
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    fn push_validated(&mut self, chunk: &FingerprintChunk) -> Result<(), Error> {
        if self.failed || self.total_samples.is_some() {
            return Err(Error::Invalid("marker failed or already complete"));
        }
        chunk.validate()?;
        if chunk.first_frame != self.next_frame {
            return Err(Error::Invalid("noncontiguous feature chunks"));
        }
        for feature in &chunk.features {
            let frame = self.next_frame;
            if frame >= self.left && frame - self.left < ANCHOR_FRAMES as u64 {
                self.before.push(feature.clone());
            }
            if frame >= self.right && frame - self.right < ANCHOR_FRAMES as u64 {
                self.after.push(feature.clone());
            }
            if let Some(inside) = &mut self.inside
                && frame >= self.inside_first
                && frame - self.inside_first < self.inside_count as u64
            {
                inside.push(feature.clone());
            }
            self.next_frame += 1;
        }
        self.total_samples = chunk.total_samples;
        Ok(())
    }

    pub fn finish(self) -> Result<AnchorDocument, Error> {
        if self.failed {
            return Err(Error::Invalid("marker failed"));
        }
        let total = self
            .total_samples
            .ok_or(Error::Invalid("source incomplete"))?;
        if self.end > total
            || self.before.len() != ANCHOR_FRAMES
            || self.after.len() != ANCHOR_FRAMES
            || self
                .inside
                .as_ref()
                .is_some_and(|v| v.len() != self.inside_count)
        {
            return Err(Error::Invalid("insufficient source context"));
        }
        let doc = AnchorDocument {
            algorithm: ALGORITHM.into(),
            before: Anchor {
                features: self.before,
            },
            after: Anchor {
                features: self.after,
            },
            before_to_start: self.start - self.left * HOP_SAMPLES,
            after_to_end: self.right.checked_mul(HOP_SAMPLES).ok_or(Error::Overflow)? - self.end,
            inside_from_start: if self.inside.is_some() {
                self.inside_first * HOP_SAMPLES - self.start
            } else {
                0
            },
            inside: self.inside.map(|features| Anchor { features }),
            marked_gap_samples: self.end - self.start,
        };
        doc.validate()?;
        Ok(doc)
    }
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct VariantGuard {
    anchor: Anchor,
    before_start: u64,
}

pub(crate) struct VariantGuardMarker {
    first: u64,
    end: u64,
    guard: VariantGuard,
}

impl VariantGuardMarker {
    pub(crate) fn new(start: u64, end: u64) -> Self {
        // Centered windows cover the mark's edges, where inside-only Hann windows taper off.
        let first = (start - WINDOW_SAMPLES / 2) / HOP_SAMPLES;
        let last = (end - 1 - WINDOW_SAMPLES / 2).div_ceil(HOP_SAMPLES);
        Self {
            first,
            end: last + 1,
            guard: VariantGuard {
                anchor: Anchor {
                    features: Vec::new(),
                },
                before_start: start - first * HOP_SAMPLES,
            },
        }
    }

    pub(crate) fn push(&mut self, chunk: &FingerprintChunk) {
        let first = self.first.max(chunk.first_frame);
        let end = self
            .end
            .min(chunk.first_frame + chunk.features.len() as u64);
        if first < end {
            self.guard.anchor.features.extend_from_slice(
                &chunk.features
                    [(first - chunk.first_frame) as usize..(end - chunk.first_frame) as usize],
            );
        }
    }

    pub(crate) fn finish(self) -> Result<VariantGuard, Error> {
        if self.guard.anchor.features.len() as u64 != self.end - self.first {
            return Err(Error::Invalid("incomplete variant guard"));
        }
        Ok(self.guard)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Policy {
    pub min_similarity: f64,
    pub min_margin: f64,
    /// False returns boundary-only proposals, never confirmation of the gap's content.
    pub require_known_inside: bool,
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            min_similarity: 0.94,
            min_margin: 0.06,
            require_known_inside: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MatchEvidence {
    pub best_similarity: f64,
    pub runner_up_similarity: f64,
    pub unique: bool,
    pub frame: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GapEvidence {
    /// Whole-gap spectral consistency, not byte equality or proof of unchanged content.
    KnownMarkedAudio,
    Unknown,
    Removed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Withheld {
    MissingOrAmbiguousBoundary,
    BoundaryOrder,
    UnknownGap,
}
#[derive(Clone, Debug)]
pub struct Interval {
    pub start_sample: u64,
    pub end_sample: u64,
    /// Nominal grid quantization, not a guaranteed bound on acoustic alignment error.
    pub uncertainty_samples: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Clock {
    #[serde(rename = "decoded-mono-pcm-8000hz")]
    DecodedMonoPcm8000Hz,
}
#[derive(Clone, Debug)]
pub struct Resolution {
    pub clock: Clock,
    pub before: MatchEvidence,
    pub after: MatchEvidence,
    pub inside: Option<MatchEvidence>,
    pub gap: GapEvidence,
    pub interval: Option<Interval>,
    pub withheld: Option<Withheld>,
    pub total_samples: u64,
}

struct Search {
    anchor: Anchor,
    ring: VecDeque<Feature>,
    silent_count: usize,
    local_check: bool,
    best: f64,
    candidates: Vec<(u64, f64, f64, bool)>,
    saturated: bool,
    per_window: bool,
}
impl Search {
    fn new(anchor: Anchor, local_check: bool) -> Self {
        Self {
            ring: VecDeque::with_capacity(anchor.features.len()),
            silent_count: 0,
            local_check,
            anchor,
            best: -1.0,
            candidates: Vec::new(),
            saturated: false,
            per_window: false,
        }
    }
    fn push(&mut self, frame: u64, feature: &Feature, policy: Policy) {
        let count = self.anchor.features.len();
        if self.ring.len() == count {
            let removed = self.ring.pop_front().expect("nonempty ring");
            self.silent_count -= usize::from(removed.bands == [0; BANDS]);
        }
        self.silent_count += usize::from(feature.bands == [0; BANDS]);
        self.ring.push_back(feature.clone());
        if self.ring.len() < count {
            return;
        }
        if 1.0 - 2.0 * self.silent_count as f64 / (count as f64)
            < policy.min_similarity - policy.min_margin
        {
            return;
        }
        // The conservative prefilter only rejects when even perfect remaining frames cannot pass.
        let mut sum = 0.0;
        let mut minimum = 1.0_f64;
        let mut residual_sum = 0.0;
        let mut residual_max = 0.0_f64;
        let mut local_sum = 0.0;
        let mut local_count = 0;
        for i in 0..count {
            let similarity = self.anchor.features[i].similarity(&self.ring[i]);
            sum += similarity;
            minimum = minimum.min(similarity);
            if self.per_window {
                let residual = self.anchor.features[i]
                    .bands
                    .iter()
                    .zip(self.ring[i].bands)
                    .map(|(&a, b)| (f64::from(a) - f64::from(b)).powi(2))
                    .sum::<f64>();
                residual_sum += residual;
                residual_max = residual_max.max(residual);
            }
            local_sum += similarity;
            local_count += 1;
            if self.local_check && (local_count == 32 || i + 1 == count) {
                if local_sum / (local_count as f64) < policy.min_similarity - policy.min_margin {
                    return;
                }
                local_sum = 0.0;
                local_count = 0;
            }
            if (sum + (count - i - 1) as f64) / (count as f64)
                < policy.min_similarity - policy.min_margin
            {
                return;
            }
        }
        let score = sum / count as f64;
        self.best = self.best.max(score);
        if score < policy.min_similarity - policy.min_margin {
            return;
        }
        if self.candidates.len() == 4096 {
            self.saturated = true;
            return;
        }
        // Pairwise rounding contributes at most one unit per band, or sqrt(BANDS) in L2.
        let quantization_floor = (BANDS as f64).sqrt();
        let residual_rms = (residual_sum / count as f64).sqrt();
        let localized_change = self.per_window
            && residual_rms <= quantization_floor
            && residual_max.sqrt() > residual_rms + quantization_floor;
        self.candidates
            .push((frame + 1 - count as u64, score, minimum, localized_change));
    }
    fn finish(self, policy: Policy) -> MatchEvidence {
        let best = self
            .candidates
            .iter()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .copied();
        let Some((frame, score, minimum, localized_change)) = best else {
            return MatchEvidence {
                best_similarity: self.best,
                runner_up_similarity: -1.0,
                unique: false,
                frame: None,
            };
        };
        let runner = self
            .candidates
            .iter()
            .filter(|(f, _, _, _)| f.abs_diff(frame) > EXCLUSION)
            .map(|(_, s, _, _)| *s)
            .fold(policy.min_similarity - policy.min_margin, f64::max);
        // Rejected alignments remain runners; a veto must not manufacture uniqueness.
        let unique = !self.saturated
            && !localized_change
            && (!self.per_window || minimum >= policy.min_similarity)
            && score >= policy.min_similarity
            && score - runner >= policy.min_margin - 1e-12;
        MatchEvidence {
            best_similarity: score,
            runner_up_similarity: runner,
            unique,
            frame: if unique { Some(frame) } else { None },
        }
    }
}

/// Bounded-memory full-listener uniqueness scan over contiguous, reusable feature chunks.
pub struct Scanner {
    doc: AnchorDocument,
    policy: Policy,
    before: Search,
    after: Search,
    inside: Option<Search>,
    guard: Option<(u64, Search)>,
    next_frame: u64,
    total_samples: Option<u64>,
    failed: bool,
}
impl Scanner {
    pub fn new(doc: AnchorDocument, policy: Policy) -> Result<Self, Error> {
        doc.validate()?;
        if !policy.min_similarity.is_finite()
            || !policy.min_margin.is_finite()
            || !(0.8..=1.0).contains(&policy.min_similarity)
            || !(0.01..=0.2).contains(&policy.min_margin)
        {
            return Err(Error::Invalid("invalid matching thresholds"));
        }
        Ok(Self {
            before: Search::new(doc.before.clone(), false),
            after: Search::new(doc.after.clone(), false),
            inside: doc.inside.clone().map(|anchor| Search::new(anchor, true)),
            guard: None,
            doc,
            policy,
            next_frame: 0,
            total_samples: None,
            failed: false,
        })
    }
    pub(crate) fn new_variant(doc: AnchorDocument, guard: VariantGuard) -> Result<Self, Error> {
        let mut scanner = Self::new(doc, Policy::default())?;
        let mut search = Search::new(guard.anchor, true);
        search.per_window = true;
        scanner.guard = Some((guard.before_start, search));
        Ok(scanner)
    }

    pub fn push(&mut self, chunk: &FingerprintChunk) -> Result<(), Error> {
        let result = self.push_validated(chunk);
        if result.is_err() {
            self.failed = true;
        }
        result
    }
    fn push_validated(&mut self, chunk: &FingerprintChunk) -> Result<(), Error> {
        if self.failed || self.total_samples.is_some() {
            return Err(Error::Invalid("scanner failed or already complete"));
        }
        chunk.validate()?;
        if chunk.first_frame != self.next_frame {
            return Err(Error::Invalid("noncontiguous feature chunks"));
        }
        for feature in &chunk.features {
            self.before.push(self.next_frame, feature, self.policy);
            self.after.push(self.next_frame, feature, self.policy);
            if let Some(inside) = &mut self.inside {
                inside.push(self.next_frame, feature, self.policy);
            }
            if let Some((_, guard)) = &mut self.guard {
                guard.push(self.next_frame, feature, self.policy);
            }
            self.next_frame += 1;
        }
        self.total_samples = chunk.total_samples;
        Ok(())
    }
    /// No candidate is accepted before complete EOF: later repetitions can invalidate uniqueness.
    pub fn finish(self) -> Result<Resolution, Error> {
        if self.failed {
            return Err(Error::Invalid("scanner failed"));
        }
        let total_samples = self
            .total_samples
            .ok_or(Error::Invalid("listener incomplete"))?;
        let before = self.before.finish(self.policy);
        let after = self.after.finish(self.policy);
        let inside = self.inside.map(|s| s.finish(self.policy));
        let mut out = Resolution {
            clock: Clock::DecodedMonoPcm8000Hz,
            before,
            after,
            inside,
            gap: GapEvidence::Unknown,
            interval: None,
            withheld: None,
            total_samples,
        };
        let (Some(left), Some(right)) = (out.before.frame, out.after.frame) else {
            out.withheld = Some(Withheld::MissingOrAmbiguousBoundary);
            return Ok(out);
        };
        let start = left
            .checked_mul(HOP_SAMPLES)
            .and_then(|s| s.checked_add(self.doc.before_to_start))
            .ok_or(Error::Overflow)?;
        let Some(end) = right
            .checked_mul(HOP_SAMPLES)
            .and_then(|s| s.checked_sub(self.doc.after_to_end))
        else {
            out.withheld = Some(Withheld::BoundaryOrder);
            return Ok(out);
        };
        if end > total_samples {
            out.withheld = Some(Withheld::BoundaryOrder);
            return Ok(out);
        }
        if start.abs_diff(end) <= HOP_SAMPLES {
            out.gap = GapEvidence::Removed;
            return Ok(out);
        }
        if start > end {
            out.withheld = Some(Withheld::BoundaryOrder);
            return Ok(out);
        }
        let same_duration = (end - start).abs_diff(self.doc.marked_gap_samples) <= HOP_SAMPLES;
        let inside_aligned = out
            .inside
            .as_ref()
            .and_then(|e| e.frame)
            .and_then(|f| f.checked_mul(HOP_SAMPLES))
            .is_some_and(|s| s.abs_diff(start + self.doc.inside_from_start) <= HOP_SAMPLES);
        let guard_aligned = self.guard.is_none_or(|(before_start, search)| {
            end - start == self.doc.marked_gap_samples
                && search
                    .finish(self.policy)
                    .frame
                    .and_then(|f| f.checked_mul(HOP_SAMPLES))
                    .and_then(|s| s.checked_add(before_start))
                    == Some(start)
        });
        if same_duration && inside_aligned && guard_aligned {
            out.gap = GapEvidence::KnownMarkedAudio;
        }
        if self.policy.require_known_inside && out.gap != GapEvidence::KnownMarkedAudio {
            out.withheld = Some(Withheld::UnknownGap);
            return Ok(out);
        }
        out.interval = Some(Interval {
            start_sample: start,
            end_sample: end,
            uncertainty_samples: HOP_SAMPLES,
        });
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> Vec<i16> {
        let mut state = 12_345_u64;
        (0..96_000)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state as i16) / 2
            })
            .collect()
    }

    #[test]
    fn cached_window_preserves_feature_bits_and_serialization() {
        let mut audio = source();
        audio[..1024].fill(0);
        audio[1024..2048].fill(i16::MAX);
        for (i, sample) in audio[2048..4096].iter_mut().enumerate() {
            *sample = if i % 2 == 0 { i16::MIN } else { i16::MAX };
        }
        for sample in &mut audio[4096..8192] {
            *sample /= 1024;
        }
        let expected: Vec<_> = audio
            .windows(512)
            .step_by(64)
            .map(extract_uncached)
            .collect();
        for block_size in [1, 997, 16_000] {
            let mut fp = Fingerprinter::new();
            for block in audio.chunks(block_size) {
                let chunk = fp.push(block).unwrap();
                let first = chunk.first_frame as usize;
                let reference = FingerprintChunk {
                    features: expected[first..first + chunk.features.len()].to_vec(),
                    ..chunk.clone()
                };
                assert_eq!(chunk.features, reference.features);
                assert_eq!(chunk.to_json().unwrap(), reference.to_json().unwrap());
            }
            assert_eq!(fp.finish().first_frame as usize, expected.len());
        }
    }

    // Keep per-frame coefficients as a bit-exact regression oracle.
    fn extract_uncached(samples: &[i16]) -> Feature {
        let mut re = [0.0_f64; 512];
        let mean = samples.iter().map(|&v| f64::from(v)).sum::<f64>() / 512.0;
        let energy = samples
            .iter()
            .map(|&v| (f64::from(v) - mean).powi(2))
            .sum::<f64>()
            / 512.0;
        if energy < 32.0_f64.powi(2) {
            return Feature { bands: [0; BANDS] };
        }
        for (i, &sample) in samples.iter().enumerate() {
            re[i] = (f64::from(sample) - mean)
                * (0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / 511.0).cos());
        }
        spectrum(re)
    }

    #[test]
    fn two_hour_cached_scan_and_marker_memory_are_bounded() {
        let audio = source();
        let doc = mark(
            &FingerprintIndex::from_samples(&audio).unwrap(),
            32_000,
            64_000,
            true,
        )
        .unwrap();
        let mut scanner = Scanner::new(doc, Policy::default()).unwrap();
        let mut marker = Marker::new(32_000, 64_000, true).unwrap();
        let total_samples = 2 * 3600 * u64::from(SAMPLE_RATE);
        let total_frames = frames_for_samples(total_samples);
        let mut next = 0;
        while next < total_frames {
            let count = (total_frames - next).min(4096) as usize;
            let chunk = FingerprintChunk {
                algorithm: ALGORITHM.into(),
                clock: Clock::DecodedMonoPcm8000Hz,
                first_frame: next,
                features: vec![Feature { bands: [0; BANDS] }; count],
                total_samples: None,
            };
            scanner.push(&chunk).unwrap();
            marker.push(&chunk).unwrap();
            assert!(scanner.before.ring.len() <= ANCHOR_FRAMES);
            assert!(scanner.after.ring.len() <= ANCHOR_FRAMES);
            assert!(scanner.inside.as_ref().unwrap().ring.len() <= MAX_FRAMES);
            assert!(scanner.before.candidates.len() <= 4096);
            assert!(marker.before.len() <= ANCHOR_FRAMES);
            assert!(marker.after.len() <= ANCHOR_FRAMES);
            assert!(marker.inside.as_ref().unwrap().len() <= MAX_FRAMES);
            next += count as u64;
        }
        let terminal = FingerprintChunk {
            algorithm: ALGORITHM.into(),
            clock: Clock::DecodedMonoPcm8000Hz,
            first_frame: next,
            features: Vec::new(),
            total_samples: Some(total_samples),
        };
        scanner.push(&terminal).unwrap();
        marker.push(&terminal).unwrap();
        assert!(scanner.finish().unwrap().interval.is_none());
        assert!(marker.finish().is_err());
    }

    #[test]
    fn variant_residual_veto_is_position_and_length_relative() {
        let exact = Feature {
            bands: std::array::from_fn(|i| if i % 2 == 0 { 32 } else { -32 }),
        };
        let mut changed = exact.clone();
        changed.bands[0] += 8;
        changed.bands[2] -= 8;
        assert!(exact.valid() && changed.valid());
        assert!(exact.similarity(&changed) > Policy::default().min_similarity);
        for count in [3, 8, 31, 64, 257] {
            for width in [0, 1, count / 2, count - 1, count] {
                for start in 0..=count - width {
                    for variant in [false, true] {
                        let mut search = Search::new(
                            Anchor {
                                features: vec![exact.clone(); count],
                            },
                            true,
                        );
                        search.per_window = variant;
                        for i in 0..count {
                            let feature = if (start..start + width).contains(&i) {
                                &changed
                            } else {
                                &exact
                            };
                            search.push(i as u64, feature, Policy::default());
                        }
                        let rms = (width as f64 * 128.0 / count as f64).sqrt();
                        let veto =
                            variant && width > 0 && rms <= 4.0 && 128.0_f64.sqrt() > rms + 4.0;
                        assert_eq!(
                            search.finish(Policy::default()).unique,
                            !veto,
                            "count={count} width={width} start={start} variant={variant}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn variant_residual_veto_does_not_require_exact_windows() {
        let exact = Feature {
            bands: std::array::from_fn(|i| if i % 2 == 0 { 32 } else { -32 }),
        };
        let mut near = exact.clone();
        near.bands[0] += 1;
        near.bands[2] -= 1;
        let mut outlier = near.clone();
        outlier.bands[0] += 8;
        outlier.bands[2] -= 8;
        assert!(near.valid() && outlier.valid());
        for has_outlier in [false, true] {
            for variant in [false, true] {
                let mut search = Search::new(
                    Anchor {
                        features: vec![exact.clone(); 64],
                    },
                    true,
                );
                search.per_window = variant;
                for i in 0..64 {
                    let feature = if has_outlier && i == 32 {
                        &outlier
                    } else {
                        &near
                    };
                    assert_ne!(feature, &exact);
                    search.push(i, feature, Policy::default());
                }
                assert_eq!(
                    search.finish(Policy::default()).unique,
                    !(variant && has_outlier)
                );
            }
        }
    }

    #[test]
    fn localized_change_veto_keeps_uniqueness_competitors() {
        let anchor = Anchor {
            features: vec![Feature { bands: [32; BANDS] }; 3],
        };
        for rejected_is_best in [false, true] {
            let mut search = Search::new(anchor.clone(), true);
            search.per_window = true;
            search.candidates = vec![
                (0, 0.99, 0.98, rejected_is_best),
                (100, 0.98, 0.97, !rejected_is_best),
            ];
            let result = search.finish(Policy::default());
            assert!(!result.unique);
            assert_eq!(result.runner_up_similarity, 0.98);
            assert!(result.frame.is_none());
        }
    }

    #[test]
    fn candidate_saturation_cannot_turn_into_unique_evidence() {
        let audio = source();
        let doc = mark(
            &FingerprintIndex::from_samples(&audio).unwrap(),
            32_000,
            64_000,
            false,
        )
        .unwrap();
        let mut search = Search::new(doc.before, false);
        search.candidates = vec![(1, 1.0, 1.0, false); 4096];
        let features = search.anchor.features.clone();
        for (frame, feature) in features.iter().enumerate() {
            search.push(frame as u64, feature, Policy::default());
        }
        assert!(search.saturated);
        assert!(!search.finish(Policy::default()).unique);
    }

    #[test]
    fn integer_similarity_preserves_float_bits() {
        fn original(a: &Feature, b: &Feature) -> f64 {
            let dot: f64 = a
                .bands
                .iter()
                .zip(b.bands)
                .map(|(&a, b)| f64::from(a) * f64::from(b))
                .sum();
            let a: f64 = a.bands.iter().map(|&x| f64::from(x).powi(2)).sum();
            let b: f64 = b.bands.iter().map(|&x| f64::from(x).powi(2)).sum();
            if a == 0.0 || b == 0.0 {
                -1.0
            } else {
                dot / (a * b).sqrt()
            }
        }

        let check = |a: [i8; BANDS], b: [i8; BANDS]| {
            let a = Feature { bands: a };
            let b = Feature { bands: b };
            assert_eq!(
                a.similarity(&b).to_bits(),
                original(&a, &b).to_bits(),
                "a={:?}, b={:?}",
                a.bands,
                b.bands
            );
        };
        for a in i8::MIN..=i8::MAX {
            for b in i8::MIN..=i8::MAX {
                check([a; BANDS], [b; BANDS]);
            }
        }
        for mask in 1_u32..(1 << BANDS) - 1 {
            let a = std::array::from_fn(|i| if mask & (1 << i) != 0 { -1 } else { 0 });
            let b = std::array::from_fn(|i| if mask & (1 << i) == 0 { -1 } else { 0 });
            check(a, b);
            check(a, b.map(|v| -v));
            check(a.map(|v| -v), b);
        }
        check([0; BANDS], [0; BANDS]);
        check([i8::MIN; BANDS], [i8::MIN; BANDS]);
        check([i8::MAX; BANDS], [i8::MIN; BANDS]);
        let mut state = 0x61d5_b7a9_32c4_e801_u64;
        for _ in 0..100_000 {
            let mut next = || {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state as i8
            };
            let a = std::array::from_fn(|_| next());
            let b = std::array::from_fn(|_| next());
            check(a, b);
            check(a, [0; BANDS]);
            check([0; BANDS], b);
            check(a, a);
        }
    }
}
