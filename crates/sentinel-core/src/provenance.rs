//! Reproducibility that survives contact with a mutable database.
//!
//! "Pin the NCBI query" does not pin the result: GenBank records are revised and
//! suppressed, and the same query re-run next year returns a different set. The
//! only thing that reproduces is a manifest of the exact inputs, by content
//! hash, together with the exact tool versions and arguments.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Provenance {
    pub run_id: String,
    pub started_at: chrono::DateTime<chrono::Utc>,
    /// Content hash of the input set. Changing one base changes this.
    pub input_digest: String,
    /// Versioned accessions actually used, so the set can be re-fetched exactly.
    pub inputs: Vec<String>,
    pub steps: Vec<Step>,
    /// Corpus snapshot the query ran against.
    pub corpus_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Step {
    pub tool: String,
    /// Captured from the binary at runtime, never hardcoded.
    pub version: String,
    pub args: Vec<String>,
    pub input_digest: String,
    pub output_digest: String,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub parameters: BTreeMap<String, String>,
}

impl Provenance {
    /// A shell script that re-runs the analysis from the recorded accessions.
    /// Emitted with every report, which is what makes a result auditable by
    /// someone who does not have this system installed.
    pub fn to_script(&self) -> String {
        let mut s = String::from("#!/usr/bin/env bash\nset -euo pipefail\n\n");
        s.push_str(&format!("# swine-sentinel run {}\n", self.run_id));
        s.push_str(&format!("# started    {}\n", self.started_at.to_rfc3339()));
        s.push_str(&format!("# corpus     {}\n", self.corpus_version));
        s.push_str(&format!("# input hash {}\n\n", self.input_digest));
        s.push_str("mkdir -p repro && cd repro\n\n");
        s.push_str("# 1. Re-fetch the exact records (versioned accessions).\n");
        s.push_str("cat > accessions.txt <<'EOF'\n");
        for a in &self.inputs {
            s.push_str(a);
            s.push('\n');
        }
        s.push_str("EOF\n\n");
        s.push_str("efetch -db nuccore -input accessions.txt -format fasta > input.fasta\n");
        s.push_str(&format!(
            "test \"$(sentinel digest input.fasta)\" = \"{}\" \\\n  || echo 'WARNING: GenBank records changed since this run' >&2\n\n",
            self.input_digest
        ));
        for (i, step) in self.steps.iter().enumerate() {
            s.push_str(&format!("# {}. {} ({})\n", i + 2, step.tool, step.version));
            s.push_str(&step.tool);
            for a in &step.args {
                s.push(' ');
                if a.contains(char::is_whitespace) {
                    s.push_str(&format!("'{a}'"));
                } else {
                    s.push_str(a);
                }
            }
            s.push_str("\n\n");
        }
        s
    }
}

/// Content digest over an ordered input set.
pub fn digest_inputs(items: &[impl AsRef<[u8]>]) -> String {
    let mut h = blake3::Hasher::new();
    for i in items {
        h.update(i.as_ref());
        h.update(b"\0");
    }
    h.finalize().to_hex().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_is_order_sensitive() {
        let a = digest_inputs(&["x", "y"]);
        let b = digest_inputs(&["y", "x"]);
        assert_ne!(a, b);
    }

    #[test]
    fn script_warns_when_genbank_drifts() {
        let p = Provenance {
            run_id: "r1".into(),
            started_at: chrono::Utc::now(),
            input_digest: "deadbeef".into(),
            inputs: vec!["OQ123456.1".into()],
            steps: vec![],
            corpus_version: "2026-12-01".into(),
        };
        let s = p.to_script();
        assert!(s.contains("OQ123456.1"));
        assert!(s.contains("GenBank records changed"));
    }
}
