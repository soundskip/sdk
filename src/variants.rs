#![doc = include_str!("../docs/variants.md")]

use std::collections::{BTreeMap, BTreeSet};

use crate::acoustic::{
    self, AnchorDocument, FingerprintChunk, Fingerprinter, GapEvidence, Interval,
};

pub const MAX_BREAKS: usize = 16;
pub const MAX_REFERENCES: usize = 32;
pub const MAX_LABELS_PER_BREAK: usize = 128;
pub const MAX_RECORDING_SAMPLES: u64 = 24 * 60 * 60 * 8_000;
pub const MAX_PCM_BLOCK: usize = 262_144;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid local variant profile: {0}")]
    Invalid(&'static str),
    #[error(transparent)]
    Acoustic(#[from] acoustic::Error),
}

fn identifier(id: &str) -> Result<(), Error> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    {
        return Err(Error::Invalid(
            "IDs require 1..64 ASCII letters, digits, _ or -",
        ));
    }
    Ok(())
}

fn bounded_chunk(chunk: &FingerprintChunk) -> Result<(), Error> {
    let end = chunk
        .first_frame()
        .checked_add(chunk.frame_count() as u64)
        .ok_or(Error::Invalid("frame clock overflow"))?;
    if end > MAX_RECORDING_SAMPLES / acoustic::HOP_SAMPLES
        || chunk
            .total_samples()
            .is_some_and(|n| n > MAX_RECORDING_SAMPLES)
    {
        return Err(Error::Invalid("recording exceeds 24 hours"));
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct Reference {
    source_id: String,
    variant_id: String,
    document: AnchorDocument,
    guard: acoustic::VariantGuard,
}

impl Reference {
    /// The entire marked interval must be a known ad fill, including every adjacent ad.
    pub fn from_samples(
        source_id: &str,
        variant_id: &str,
        samples: &[i16],
        start_sample: u64,
        end_sample: u64,
    ) -> Result<Self, Error> {
        if samples.len() as u64 > MAX_RECORDING_SAMPLES {
            return Err(Error::Invalid("recording exceeds 24 hours"));
        }
        let mut marker = ReferenceMarker::new(source_id, variant_id, start_sample, end_sample)?;
        let mut fp = Fingerprinter::new();
        for block in samples.chunks(MAX_PCM_BLOCK) {
            marker.push(&fp.push(block)?)?;
        }
        marker.push(&fp.finish())?;
        marker.finish()
    }

    pub fn source_id(&self) -> &str {
        &self.source_id
    }

    pub fn variant_id(&self) -> &str {
        &self.variant_id
    }
}

/// Retains marked features and outside context, without retaining the source recording.
pub struct ReferenceMarker {
    source_id: String,
    variant_id: String,
    marker: acoustic::Marker,
    guard: acoustic::VariantGuardMarker,
    failed: bool,
}

impl ReferenceMarker {
    pub fn new(
        source_id: &str,
        variant_id: &str,
        start_sample: u64,
        end_sample: u64,
    ) -> Result<Self, Error> {
        identifier(source_id)?;
        identifier(variant_id)?;
        if end_sample > MAX_RECORDING_SAMPLES {
            return Err(Error::Invalid("recording exceeds 24 hours"));
        }
        Ok(Self {
            source_id: source_id.into(),
            variant_id: variant_id.into(),
            marker: acoustic::Marker::new(start_sample, end_sample, true)?,
            guard: acoustic::VariantGuardMarker::new(start_sample, end_sample),
            failed: false,
        })
    }

    pub fn push(&mut self, chunk: &FingerprintChunk) -> Result<(), Error> {
        let result = if self.failed {
            Err(Error::Invalid("reference marker failed"))
        } else {
            bounded_chunk(chunk).and_then(|()| self.marker.push(chunk).map_err(Error::from))
        };
        self.failed |= result.is_err();
        if result.is_ok() {
            self.guard.push(chunk);
        }
        result
    }

    pub fn finish(self) -> Result<Reference, Error> {
        if self.failed {
            return Err(Error::Invalid("reference marker failed"));
        }
        Ok(Reference {
            source_id: self.source_id,
            variant_id: self.variant_id,
            document: self.marker.finish()?,
            guard: self.guard.finish()?,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Label {
    Sponsor,
    Editorial,
    Abstain,
}

#[derive(Clone, Debug)]
pub struct CommunityLabel {
    pub source_id: String,
    pub label: Label,
}

#[derive(Clone, Debug)]
pub struct BreakProfile {
    break_id: String,
    references: Vec<Reference>,
    labels: Vec<CommunityLabel>,
}

impl BreakProfile {
    /// Source IDs must describe independent provenance established by the caller.
    pub fn new(
        break_id: &str,
        references: Vec<Reference>,
        labels: Vec<CommunityLabel>,
    ) -> Result<Self, Error> {
        identifier(break_id)?;
        if references.is_empty() || references.len() > MAX_REFERENCES {
            return Err(Error::Invalid("break requires 1..32 references"));
        }
        if labels.len() > MAX_LABELS_PER_BREAK {
            return Err(Error::Invalid("break exceeds 128 labels"));
        }
        for label in &labels {
            identifier(&label.source_id)?;
        }
        // Reimporting the same source material cannot create additional acoustic votes.
        let mut seen = BTreeSet::new();
        let mut unique = Vec::new();
        for reference in references {
            let key = (
                reference.source_id.clone(),
                reference.document.to_json()?,
                serde_json::to_string(&reference.guard).map_err(acoustic::Error::from)?,
            );
            if seen.insert(key) {
                unique.push(reference);
            }
        }
        Ok(Self {
            break_id: break_id.into(),
            references: unique,
            labels,
        })
    }
}

#[derive(Clone, Debug)]
pub struct Profile {
    breaks: Vec<BreakProfile>,
}

impl Profile {
    pub fn new(breaks: Vec<BreakProfile>) -> Result<Self, Error> {
        if breaks.is_empty() || breaks.len() > MAX_BREAKS {
            return Err(Error::Invalid("profile requires 1..16 breaks"));
        }
        if breaks.iter().map(|b| b.references.len()).sum::<usize>() > MAX_REFERENCES {
            return Err(Error::Invalid("profile exceeds 32 references"));
        }
        let mut ids = BTreeSet::new();
        for item in &breaks {
            if !ids.insert(&item.break_id) {
                return Err(Error::Invalid("duplicate break ID"));
            }
        }
        Ok(Self { breaks })
    }

    pub fn scanner(&self) -> Result<Scanner, Error> {
        let mut scans = Vec::new();
        for item in &self.breaks {
            let mut references = Vec::new();
            for reference in &item.references {
                references.push((
                    reference.source_id.clone(),
                    reference.variant_id.clone(),
                    acoustic::Scanner::new_variant(
                        reference.document.clone(),
                        reference.guard.clone(),
                    )?,
                ));
            }
            scans.push(BreakScan {
                break_id: item.break_id.clone(),
                labels: item.labels.clone(),
                references,
            });
        }
        Ok(Scanner {
            scans,
            failed: false,
        })
    }

    /// Uses the same strict policy and EOF requirement as the streaming interface.
    pub fn verify(&self, samples: &[i16]) -> Result<Verification, Error> {
        if samples.len() as u64 > MAX_RECORDING_SAMPLES {
            return Err(Error::Invalid("recording exceeds 24 hours"));
        }
        let mut scanner = self.scanner()?;
        let mut fp = Fingerprinter::new();
        for block in samples.chunks(MAX_PCM_BLOCK) {
            scanner.push(&fp.push(block)?)?;
        }
        scanner.push(&fp.finish())?;
        scanner.finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Withhold,
    ReviewOnly,
    /// Evidence eligible for an explicit caller policy; never permission to skip.
    StrongCandidate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    NoCompleteKnownVariant,
    ConflictingLocalIntervals,
    CommunityDisagreement,
    InsufficientIndependentLabels,
    OverlappingBreaks,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommunityEvidence {
    pub independent_sponsor_sources: usize,
    pub editorial_sources: usize,
    pub abstaining_sources: usize,
    pub conflicting_sources: usize,
    pub duplicate_labels: usize,
    pub reference_linked_sponsor_sources: usize,
}

#[derive(Clone, Debug)]
pub struct ReferenceEvidence {
    pub source_id: String,
    pub variant_id: String,
    pub acoustic: acoustic::Resolution,
}

#[derive(Clone, Debug)]
pub struct Candidate {
    pub interval: Interval,
    pub matched_variant_ids: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Decision {
    pub break_id: String,
    pub level: Level,
    pub reasons: Vec<Reason>,
    pub candidate: Option<Candidate>,
    pub local: Vec<ReferenceEvidence>,
    pub community: CommunityEvidence,
}

#[derive(Clone, Debug)]
pub struct Verification {
    pub clock: acoustic::Clock,
    pub total_samples: u64,
    pub decisions: Vec<Decision>,
}

struct BreakScan {
    break_id: String,
    labels: Vec<CommunityLabel>,
    references: Vec<(String, String, acoustic::Scanner)>,
}

pub struct Scanner {
    scans: Vec<BreakScan>,
    failed: bool,
}

impl Scanner {
    pub fn push(&mut self, chunk: &FingerprintChunk) -> Result<(), Error> {
        let result = self.push_validated(chunk);
        self.failed |= result.is_err();
        result
    }

    fn push_validated(&mut self, chunk: &FingerprintChunk) -> Result<(), Error> {
        if self.failed {
            return Err(Error::Invalid("profile scanner failed"));
        }
        bounded_chunk(chunk)?;
        for item in &mut self.scans {
            for (_, _, scanner) in &mut item.references {
                scanner.push(chunk)?;
            }
        }
        Ok(())
    }

    /// Later repetitions can invalidate a candidate, so no decision is emitted before EOF.
    pub fn finish(self) -> Result<Verification, Error> {
        if self.failed {
            return Err(Error::Invalid("profile scanner failed"));
        }
        let mut decisions = Vec::new();
        let mut total_samples = 0;
        for item in self.scans {
            let mut local = Vec::new();
            for (source_id, variant_id, scanner) in item.references {
                let acoustic = scanner.finish()?;
                total_samples = acoustic.total_samples;
                local.push(ReferenceEvidence {
                    source_id,
                    variant_id,
                    acoustic,
                });
            }
            decisions.push(decide(item.break_id, local, item.labels));
        }
        // Even a community-withheld break can expose an overlapping local interpretation.
        let intervals: Vec<Vec<_>> = decisions
            .iter()
            .map(|d| {
                d.local
                    .iter()
                    .filter_map(|r| r.acoustic.interval.clone())
                    .collect()
            })
            .collect();
        for i in 0..decisions.len() {
            let overlaps = intervals.iter().enumerate().any(|(j, others)| {
                i != j
                    && intervals[i].iter().any(|a| {
                        others
                            .iter()
                            .any(|b| a.start_sample < b.end_sample && b.start_sample < a.end_sample)
                    })
            });
            if overlaps {
                withhold(&mut decisions[i], Reason::OverlappingBreaks);
            }
        }
        Ok(Verification {
            clock: acoustic::Clock::DecodedMonoPcm8000Hz,
            total_samples,
            decisions,
        })
    }
}

fn withhold(decision: &mut Decision, reason: Reason) {
    decision.level = Level::Withhold;
    decision.candidate = None;
    if !decision.reasons.contains(&reason) {
        decision.reasons.push(reason);
    }
}

fn community(labels: Vec<CommunityLabel>, local: &[ReferenceEvidence]) -> CommunityEvidence {
    let reference_sources: BTreeSet<_> = local.iter().map(|r| r.source_id.as_str()).collect();
    let mut sources: BTreeMap<String, Vec<Label>> = BTreeMap::new();
    let mut out = CommunityEvidence::default();
    for label in labels {
        let votes = sources.entry(label.source_id).or_default();
        if votes.contains(&label.label) {
            out.duplicate_labels += 1;
        } else {
            votes.push(label.label);
        }
    }
    for (source, votes) in sources {
        if votes.len() != 1 {
            out.conflicting_sources += 1;
        } else {
            match votes[0] {
                Label::Sponsor if reference_sources.contains(source.as_str()) => {
                    out.reference_linked_sponsor_sources += 1;
                }
                Label::Sponsor => out.independent_sponsor_sources += 1,
                Label::Editorial => out.editorial_sources += 1,
                Label::Abstain => out.abstaining_sources += 1,
            }
        }
    }
    out
}

fn decide(
    break_id: String,
    local: Vec<ReferenceEvidence>,
    labels: Vec<CommunityLabel>,
) -> Decision {
    let community = community(labels, &local);
    let matches: Vec<_> = local
        .iter()
        .filter(|r| {
            r.acoustic.gap == GapEvidence::KnownMarkedAudio && r.acoustic.withheld.is_none()
        })
        .filter_map(|r| r.acoustic.interval.as_ref().map(|interval| (r, interval)))
        .collect();
    let mut reasons = Vec::new();
    let mut candidate = None;
    if let Some((_, first)) = matches.first() {
        // Alternatives must identify the same complete break; never union conflicting boundaries.
        if matches
            .iter()
            .any(|(_, i)| i.start_sample != first.start_sample || i.end_sample != first.end_sample)
        {
            reasons.push(Reason::ConflictingLocalIntervals);
        } else {
            let variants: BTreeSet<_> = matches.iter().map(|(r, _)| r.variant_id.clone()).collect();
            candidate = Some(Candidate {
                interval: (*first).clone(),
                matched_variant_ids: variants.into_iter().collect(),
            });
        }
    } else {
        reasons.push(Reason::NoCompleteKnownVariant);
    }
    if community.editorial_sources > 0 || community.conflicting_sources > 0 {
        reasons.push(Reason::CommunityDisagreement);
    }
    let level = if !reasons.is_empty() {
        candidate = None;
        Level::Withhold
    } else if community.independent_sponsor_sources < 2 {
        reasons.push(Reason::InsufficientIndependentLabels);
        Level::ReviewOnly
    } else {
        Level::StrongCandidate
    };
    Decision {
        break_id,
        level,
        reasons,
        candidate,
        local,
        community,
    }
}
