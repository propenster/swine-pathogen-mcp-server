//! MAFFT.
//!
//! The mode matters more than it looks. For surveillance the default is
//! [`AlignMode::AddToReference`]: new sequences are added to a frozen curated
//! reference alignment rather than everything being re-aligned from scratch.
//! That keeps column coordinates stable between runs — without it, every weekly
//! run shifts the alignment and the "divergence" you measure is partly just
//! alignment churn.

use crate::proc::{self, Limits, ProgressSink};
use crate::{Result, ToolError};
use sentinel_core::fasta::{self, FastaRecord};
use serde::{Deserialize, Serialize};
use std::path::Path;
use tokio::sync::watch;

const TOOL: &str = "mafft";
/// Above this, MAFFT's accurate modes stop being interactive on a small box.
const MAX_SEQS_LINSI: usize = 500;
const MAX_SEQS_ANY: usize = 50_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AlignMode {
    /// `--add` against a frozen reference alignment. Stable coordinates, fast,
    /// and the right default for routine surveillance.
    AddToReference,
    /// `--auto`. For a standalone cohort with no reference.
    Auto,
    /// `--localpair --maxiterate 1000` (L-INS-i). Highest accuracy, small sets
    /// only — this is where people accidentally start a 6-hour job.
    Accurate,
}

#[derive(Debug, Clone)]
pub struct AlignRequest {
    pub mode: AlignMode,
    pub input: Vec<FastaRecord>,
    /// Required for [`AlignMode::AddToReference`].
    pub reference_alignment: Option<std::path::PathBuf>,
    pub limits: Limits,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Alignment {
    pub records: Vec<AlignedRecord>,
    pub columns: usize,
    pub tool_version: String,
    pub args: Vec<String>,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlignedRecord {
    pub id: String,
    pub seq: String,
}

pub async fn version() -> Result<String> {
    proc::version_of(TOOL, "--version").await
}

pub async fn align(
    req: AlignRequest,
    workdir: &Path,
    cancel: watch::Receiver<bool>,
    progress: Option<ProgressSink>,
) -> Result<Alignment> {
    let n = req.input.len();
    let max = match req.mode {
        AlignMode::Accurate => MAX_SEQS_LINSI,
        _ => MAX_SEQS_ANY,
    };
    if n > max {
        return Err(ToolError::CohortTooLarge { tool: TOOL, n, max });
    }
    if n < 2 && req.mode != AlignMode::AddToReference {
        return Err(ToolError::Failed {
            tool: TOOL,
            code: 0,
            stderr: "alignment needs at least two sequences".into(),
        });
    }

    let input_path = workdir.join("input.fasta");
    tokio::fs::write(&input_path, fasta::write(&req.input)).await?;

    let mut args: Vec<String> = vec!["--quiet".into(), "--thread".into(), req.limits.threads.to_string()];
    match req.mode {
        AlignMode::AddToReference => {
            let r = req.reference_alignment.as_ref().ok_or_else(|| ToolError::Failed {
                tool: TOOL,
                code: 0,
                stderr: "add_to_reference requires a reference alignment".into(),
            })?;
            // --keeplength holds the reference coordinate system fixed, so
            // position 211 means the same thing this week as last week.
            args.push("--add".into());
            args.push(input_path.display().to_string());
            args.push("--keeplength".into());
            args.push(r.display().to_string());
        }
        AlignMode::Auto => {
            args.push("--auto".into());
            args.push(input_path.display().to_string());
        }
        AlignMode::Accurate => {
            args.push("--localpair".into());
            args.push("--maxiterate".into());
            args.push("1000".into());
            args.push(input_path.display().to_string());
        }
    }

    let version = version().await?;
    let out = proc::run(TOOL, &args, &req.limits, cancel, progress).await?;
    let parsed = fasta::parse(&out.stdout)?;
    let columns = parsed.first().map(|r| r.seq.len()).unwrap_or(0);

    if parsed.iter().any(|r| r.seq.len() != columns) {
        return Err(ToolError::Failed {
            tool: TOOL,
            code: 0,
            stderr: "ragged alignment returned; refusing to pass downstream".into(),
        });
    }

    Ok(Alignment {
        records: parsed
            .into_iter()
            .map(|r| AlignedRecord { id: r.id, seq: String::from_utf8_lossy(&r.seq).into_owned() })
            .collect(),
        columns,
        tool_version: version,
        args,
        duration_ms: out.duration_ms,
    })
}

impl Alignment {
    /// Columns that are gap in more than `threshold` of rows. Trimming these
    /// before tree inference removes the long-branch artefacts that short,
    /// partial submissions otherwise create.
    pub fn gappy_columns(&self, threshold: f64) -> Vec<usize> {
        let rows = self.records.len().max(1);
        (0..self.columns)
            .filter(|&c| {
                let gaps = self
                    .records
                    .iter()
                    .filter(|r| matches!(r.seq.as_bytes().get(c), Some(b'-') | Some(b'.')))
                    .count();
                gaps as f64 / rows as f64 > threshold
            })
            .collect()
    }

    pub fn to_fasta(&self) -> String {
        let mut s = String::new();
        for r in &self.records {
            s.push('>');
            s.push_str(&r.id);
            s.push('\n');
            s.push_str(&r.seq);
            s.push('\n');
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aln(rows: &[(&str, &str)]) -> Alignment {
        Alignment {
            records: rows
                .iter()
                .map(|(i, s)| AlignedRecord { id: i.to_string(), seq: s.to_string() })
                .collect(),
            columns: rows[0].1.len(),
            tool_version: "test".into(),
            args: vec![],
            duration_ms: 0,
        }
    }

    #[test]
    fn gappy_column_detection() {
        let a = aln(&[("a", "AC-GT"), ("b", "AC-GT"), ("c", "AC-GT")]);
        assert_eq!(a.gappy_columns(0.5), vec![2]);
    }

    #[test]
    fn roundtrip_to_fasta() {
        let a = aln(&[("a", "ACGT"), ("b", "ACGT")]);
        let parsed = sentinel_core::fasta::parse(&a.to_fasta()).unwrap();
        assert_eq!(parsed.len(), 2);
    }
}
