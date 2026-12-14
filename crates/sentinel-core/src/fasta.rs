//! Minimal streaming FASTA reader plus the QC that gates everything downstream.

use crate::record::QualityFlags;
use crate::{CoreError, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FastaRecord {
    pub id: String,
    pub description: Option<String>,
    pub seq: Vec<u8>,
}

impl FastaRecord {
    pub fn hash(&self) -> String {
        let ungapped: Vec<u8> = self
            .seq
            .iter()
            .filter(|b| **b != b'-' && **b != b'.')
            .map(|b| b.to_ascii_uppercase())
            .collect();
        blake3::hash(&ungapped).to_hex().to_string()
    }

    pub fn quality(&self, expected_len: usize) -> QualityFlags {
        let total = self.seq.len().max(1) as f64;
        let mut ambiguous = 0usize;
        let mut gaps = 0usize;
        let mut called = 0usize;
        for b in &self.seq {
            match b.to_ascii_uppercase() {
                b'A' | b'C' | b'G' | b'T' | b'U' => called += 1,
                b'-' | b'.' => gaps += 1,
                _ => ambiguous += 1,
            }
        }
        QualityFlags {
            ambiguous_fraction: ambiguous as f64 / total,
            gap_fraction: gaps as f64 / total,
            coverage: if expected_len == 0 {
                1.0
            } else {
                (called as f64 / expected_len as f64).min(1.0)
            },
            premature_stop: false,
            frameshift_suspected: called % 3 != 0 && expected_len % 3 == 0,
        }
    }
}

/// Parses FASTA text. Rejects malformed input loudly rather than returning a
/// partial set — a silently truncated cohort is worse than an error.
pub fn parse(input: &str) -> Result<Vec<FastaRecord>> {
    let mut out: Vec<FastaRecord> = Vec::new();
    let mut cur: Option<FastaRecord> = None;

    for (lineno, line) in input.lines().enumerate() {
        let line = line.trim_end();
        if line.is_empty() {
            continue;
        }
        if let Some(header) = line.strip_prefix('>') {
            if let Some(prev) = cur.take() {
                push_checked(&mut out, prev)?;
            }
            let header = header.trim();
            if header.is_empty() {
                return Err(CoreError::Fasta(format!("empty header at line {}", lineno + 1)));
            }
            let (id, desc) = match header.split_once(char::is_whitespace) {
                Some((i, d)) => (i.to_string(), Some(d.trim().to_string())),
                None => (header.to_string(), None),
            };
            cur = Some(FastaRecord { id, description: desc, seq: Vec::new() });
        } else {
            match cur.as_mut() {
                Some(r) => r.seq.extend(line.bytes().filter(|b| !b.is_ascii_whitespace())),
                None => {
                    return Err(CoreError::Fasta(format!(
                        "sequence data before any header at line {}",
                        lineno + 1
                    )))
                }
            }
        }
    }
    if let Some(prev) = cur {
        push_checked(&mut out, prev)?;
    }
    if out.is_empty() {
        return Err(CoreError::Fasta("no records found".into()));
    }
    Ok(out)
}

fn push_checked(out: &mut Vec<FastaRecord>, r: FastaRecord) -> Result<()> {
    if r.seq.is_empty() {
        return Err(CoreError::Fasta(format!("record {} has no sequence", r.id)));
    }
    if out.iter().any(|e| e.id == r.id) {
        return Err(CoreError::Fasta(format!("duplicate record id {}", r.id)));
    }
    out.push(r);
    Ok(())
}

pub fn write(records: &[FastaRecord]) -> String {
    let mut s = String::new();
    for r in records {
        s.push('>');
        s.push_str(&r.id);
        if let Some(d) = &r.description {
            s.push(' ');
            s.push_str(d);
        }
        s.push('\n');
        for chunk in r.seq.chunks(60) {
            s.push_str(&String::from_utf8_lossy(chunk));
            s.push('\n');
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORF5_LEN: usize = 603;

    #[test]
    fn parses_multi_record_fasta() {
        let r = parse(">a desc here\nACGT\nACGT\n>b\nTTTT\n").unwrap();
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].seq, b"ACGTACGT");
        assert_eq!(r[0].description.as_deref(), Some("desc here"));
    }

    #[test]
    fn duplicate_ids_are_an_error_not_a_silent_overwrite() {
        assert!(parse(">a\nACGT\n>a\nTTTT\n").is_err());
    }

    #[test]
    fn headerless_data_is_rejected() {
        assert!(parse("ACGT\n").is_err());
    }

    #[test]
    fn identical_sequences_hash_alike_regardless_of_gaps_or_case() {
        let a = parse(">a\nacgt\n").unwrap().remove(0);
        let b = parse(">b\nAC-GT\n").unwrap().remove(0);
        assert_eq!(a.hash(), b.hash());
    }

    #[test]
    fn short_sequences_fail_analysis_grade() {
        let r = parse(">a\nACGTACGTAC\n").unwrap().remove(0);
        assert!(!r.quality(ORF5_LEN).is_analysis_grade());
    }

    #[test]
    fn ambiguity_heavy_sequences_fail_analysis_grade() {
        let seq = format!(">a\n{}{}\n", "A".repeat(560), "N".repeat(43));
        let r = parse(&seq).unwrap().remove(0);
        let q = r.quality(ORF5_LEN);
        assert!(q.ambiguous_fraction > 0.01);
        assert!(!q.is_analysis_grade());
        assert!(!q.reasons().is_empty());
    }
}
