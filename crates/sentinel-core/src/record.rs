//! The unit of the corpus: one sequence plus the metadata you can group on.

use crate::normalize::{CollectionDate, Geography, Host};
use crate::taxonomy::{Classification, RflpPattern};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Pathogen {
    Prrsv1,
    Prrsv2,
    SwineIav,
}

impl Pathogen {
    pub fn id(&self) -> &'static str {
        match self {
            Self::Prrsv1 => "prrsv-1",
            Self::Prrsv2 => "prrsv-2",
            Self::SwineIav => "swiav",
        }
    }
}

/// Gene or genome segment. For IAV the segment number is carried alongside the
/// name because segment identity, not gene name, is what reassortment is about.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Segment {
    pub name: String,
    pub number: Option<u8>,
}

impl Segment {
    pub fn gene(name: &str) -> Self {
        Self { name: name.to_string(), number: None }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SequenceRecord {
    /// Versioned accession (`OQ123456.1`). The version is load-bearing:
    /// GenBank records are mutable, and an unversioned accession does not
    /// identify the bytes an analysis actually ran on.
    pub accession: String,
    pub pathogen: Pathogen,
    pub segment: Segment,
    pub strain_name: Option<String>,
    pub collected: Option<CollectionDate>,
    /// Date the record became visible in GenBank. Distinct from collection date
    /// and the one that matters for "what is new since last run".
    pub released: Option<chrono::NaiveDate>,
    pub geography: Geography,
    pub host: Host,
    pub length: usize,
    /// blake3 of the uppercased, ungapped sequence. Identical sequences
    /// submitted under different accessions collapse to one hash, which is how
    /// duplicate submissions stop inflating lineage frequencies.
    pub sequence_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classification: Option<Classification>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rflp: Option<RflpPattern>,
    pub qc: QualityFlags,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QualityFlags {
    pub ambiguous_fraction: f64,
    pub gap_fraction: f64,
    /// Fraction of the expected gene length covered.
    pub coverage: f64,
    pub premature_stop: bool,
    pub frameshift_suspected: bool,
}

impl QualityFlags {
    /// Sequences failing this are excluded from frequency statistics and from
    /// divergence screening, where a truncated or ambiguity-laden sequence is
    /// the single most common cause of a false "this looks new" call.
    pub fn is_analysis_grade(&self) -> bool {
        self.ambiguous_fraction <= 0.01
            && self.coverage >= 0.90
            && !self.premature_stop
            && !self.frameshift_suspected
    }

    pub fn reasons(&self) -> Vec<String> {
        let mut v = Vec::new();
        if self.ambiguous_fraction > 0.01 {
            v.push(format!("{:.1}% ambiguous bases", self.ambiguous_fraction * 100.0));
        }
        if self.coverage < 0.90 {
            v.push(format!("{:.0}% of expected gene length", self.coverage * 100.0));
        }
        if self.premature_stop {
            v.push("premature stop codon".into());
        }
        if self.frameshift_suspected {
            v.push("suspected frameshift".into());
        }
        v
    }
}
