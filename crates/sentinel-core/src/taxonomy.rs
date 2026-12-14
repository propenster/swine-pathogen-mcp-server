//! Lineage and clade nomenclature.
//!
//! ## Why this module exists
//!
//! Classification labels are the primary output of this system and the thing a
//! diagnostician will act on. Three failure modes are easy to hit and expensive:
//!
//! 1. **Using the wrong nomenclature for the region.** US and European swine IAV
//!    are classified under different systems. Reporting a European genotype for
//!    an Iowa sequence is not a rounding error — it's a wrong answer.
//! 2. **Mixing HA-clade names with internal-gene lineages.** `1A.3.3.2` names an
//!    H1 *hemagglutinin* clade. There is no such thing as "a PB2 of clade
//!    1A.3.3.2"; internal genes carry their own lineage labels (TRIG, pdm, LAIV).
//! 3. **Letting the nomenclature version float.** Lineage definitions are
//!    revised. A label without a scheme version is not reproducible.
//!
//! Every label this crate emits is therefore a [`Classification`] carrying the
//! scheme and scheme version that produced it.

use serde::{Deserialize, Serialize};
use std::fmt;

/// A versioned classification scheme. Labels are only comparable within a scheme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scheme {
    /// PRRSV-2 ORF5 lineages/sublineages, Yim-Im et al. 2023
    /// (11 lineages L1-L11; 21 sublineages; L1C resolved to L1C.1-L1C.5).
    /// Note there is no L1G in this scheme.
    Prrsv2Orf5YimIm2023,
    /// PRRSV-1 ORF5 subtypes (subtype 1 Global, subtype 1 Russia, subtypes 2-4).
    Prrsv1Orf5Subtype,
    /// Global swine H1 HA nomenclature, Anderson et al. 2016 with 2021 revisions.
    /// This is the system used for US swine surveillance (octoFLU).
    SwineH1GlobalAnderson,
    /// US swine H3 HA clades (e.g. 1990.4.a, 2010.1, 2010.2).
    /// Distinct from human seasonal H3N2 clade names (3C.2a etc.) — do not mix.
    SwineH3UsAnderson,
    /// Internal gene (PB2/PB1/PA/NP/M/NS) evolutionary lineage in US swine.
    SwineInternalGeneUs,
    /// European swine IAV genotypes (ANSES harmonised nomenclature).
    /// Correct for European isolates; NOT appropriate for US surveillance.
    SwineIavEuropeAnses,
}

impl Scheme {
    pub fn id(&self) -> &'static str {
        match self {
            Self::Prrsv2Orf5YimIm2023 => "prrsv2-orf5-yimim2023",
            Self::Prrsv1Orf5Subtype => "prrsv1-orf5-subtype",
            Self::SwineH1GlobalAnderson => "swine-h1-global-anderson",
            Self::SwineH3UsAnderson => "swine-h3-us-anderson",
            Self::SwineInternalGeneUs => "swine-internal-gene-us",
            Self::SwineIavEuropeAnses => "swine-iav-europe-anses",
        }
    }

    /// Geographic scope the scheme was built for. Classifying outside this scope
    /// is allowed but is surfaced to the caller as a warning, never silently.
    pub fn geographic_scope(&self) -> GeoScope {
        match self {
            Self::Prrsv2Orf5YimIm2023 | Self::Prrsv1Orf5Subtype => GeoScope::Global,
            Self::SwineH1GlobalAnderson => GeoScope::Global,
            Self::SwineH3UsAnderson | Self::SwineInternalGeneUs => GeoScope::NorthAmerica,
            Self::SwineIavEuropeAnses => GeoScope::Europe,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GeoScope {
    Global,
    NorthAmerica,
    Europe,
}

/// A single classification call with the evidence that produced it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Classification {
    pub scheme: Scheme,
    /// Version of the reference dataset / scaffold set actually used at runtime.
    pub scheme_version: String,
    /// e.g. "L1C.5", "1A.3.3.2", "1990.4.a"
    pub label: String,
    /// Coarser grouping where the scheme is hierarchical, e.g. "L1" for "L1C.5".
    pub parent_label: Option<String>,
    /// Support for the call. Semantics depend on `method`; always in 0.0..=1.0.
    pub support: f64,
    pub method: ClassificationMethod,
    /// Non-fatal concerns a human should see (scope mismatch, low coverage, ...).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClassificationMethod {
    /// Nextclade reference-tree placement; support = private-mutation-adjusted
    /// confidence derived from the nearest-node match.
    NextcladePlacement,
    /// Best BLAST hit against a curated scaffold set (the octoFLU approach);
    /// support = fractional identity to the best reference.
    BlastScaffold,
    /// Maximum-likelihood phylogenetic placement; support = likelihood weight ratio.
    MlPlacement,
}

/// Historical RFLP typing for PRRSV-2 ORF5.
///
/// Retained because practitioners still speak in RFLP patterns, but it is a poor
/// proxy for lineage: a single pattern spans multiple sublineages and the
/// mapping is many-to-many. Always report lineage alongside, never RFLP alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RflpPattern(pub u8, pub u8, pub u8);

impl fmt::Display for RflpPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{}-{}", self.0, self.1, self.2)
    }
}

impl RflpPattern {
    pub fn parse(s: &str) -> Option<Self> {
        let mut it = s.trim().split('-');
        let a = it.next()?.parse().ok()?;
        let b = it.next()?.parse().ok()?;
        let c = it.next()?.parse().ok()?;
        if it.next().is_some() {
            return None;
        }
        Some(Self(a, b, c))
    }

    /// True where the pattern is known to be strongly polyphyletic across
    /// sublineages, so that quoting it without a lineage call would mislead.
    pub fn is_ambiguous(&self) -> bool {
        matches!(
            (self.0, self.1, self.2),
            (1, 4, 4) | (1, 8, 4) | (1, 7, 4) | (2, 5, 2)
        )
    }
}

/// Which scheme applies to a given pathogen, gene and sampling region.
///
/// Returning the *wrong* scheme silently is the failure this function exists to
/// prevent, so an unsupported combination is an explicit `None` rather than a
/// fallback to whatever dataset happens to be installed.
pub fn scheme_for(pathogen: &str, gene: &str, country: Option<&str>) -> Option<Scheme> {
    let gene_up = gene.to_ascii_uppercase();
    match pathogen.to_ascii_lowercase().as_str() {
        "prrsv-2" | "prrsv2" => (gene_up == "ORF5").then_some(Scheme::Prrsv2Orf5YimIm2023),
        "prrsv-1" | "prrsv1" => (gene_up == "ORF5").then_some(Scheme::Prrsv1Orf5Subtype),
        "swiav" | "iav-s" | "swine-iav" => {
            let european = matches!(
                country.map(str::to_ascii_uppercase).as_deref(),
                Some("FRANCE" | "DENMARK" | "SPAIN" | "GERMANY" | "ITALY" | "NETHERLANDS"
                    | "UNITED KINGDOM" | "BELGIUM" | "POLAND" | "IRELAND")
            );
            match gene_up.as_str() {
                "HA" | "H1" if european => Some(Scheme::SwineIavEuropeAnses),
                "HA" | "H1" => Some(Scheme::SwineH1GlobalAnderson),
                "H3" if european => Some(Scheme::SwineIavEuropeAnses),
                "H3" => Some(Scheme::SwineH3UsAnderson),
                "PB2" | "PB1" | "PA" | "NP" | "MP" | "M" | "NS" if !european => {
                    Some(Scheme::SwineInternalGeneUs)
                }
                "PB2" | "PB1" | "PA" | "NP" | "MP" | "M" | "NS" => {
                    Some(Scheme::SwineIavEuropeAnses)
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// Guard against the category error of attaching an HA-clade label to an
/// internal gene. Called before any classification is persisted.
pub fn label_is_coherent(scheme: Scheme, gene: &str) -> bool {
    let gene_up = gene.to_ascii_uppercase();
    let internal = matches!(
        gene_up.as_str(),
        "PB2" | "PB1" | "PA" | "NP" | "MP" | "M" | "NS"
    );
    match scheme {
        Scheme::SwineH1GlobalAnderson | Scheme::SwineH3UsAnderson => !internal,
        Scheme::SwineInternalGeneUs => internal,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn us_and_european_swine_iav_use_different_schemes() {
        assert_eq!(
            scheme_for("swIAV", "HA", Some("USA")),
            Some(Scheme::SwineH1GlobalAnderson)
        );
        assert_eq!(
            scheme_for("swIAV", "HA", Some("France")),
            Some(Scheme::SwineIavEuropeAnses)
        );
    }

    #[test]
    fn ha_clade_scheme_rejected_for_internal_genes() {
        assert!(!label_is_coherent(Scheme::SwineH1GlobalAnderson, "PB2"));
        assert!(label_is_coherent(Scheme::SwineInternalGeneUs, "PB2"));
        assert!(label_is_coherent(Scheme::SwineH1GlobalAnderson, "HA"));
    }

    #[test]
    fn prrsv_orf5_only() {
        assert!(scheme_for("PRRSV-2", "ORF5", None).is_some());
        assert!(scheme_for("PRRSV-2", "NSP2", None).is_none());
    }

    #[test]
    fn promiscuous_rflp_patterns_are_flagged() {
        assert!(RflpPattern::parse("1-4-4").unwrap().is_ambiguous());
        assert!(RflpPattern::parse("1-7-4").unwrap().is_ambiguous());
        assert_eq!(RflpPattern::parse("1-4").map(|_| ()), None);
    }
}
