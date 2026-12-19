//! Intent routing.
//!
//! The first version let the model plan freely across eleven tools. A 4B model
//! on CPU responded by reasoning about the tool list for several minutes and
//! never emitting a call — it narrated what it would do, then hit the token
//! limit mid-sentence.
//!
//! That is not a tuning problem. Open-ended planning is the hardest thing you
//! can ask of a small model, and it is work this application does not need the
//! model to do: the chaining is deterministic and belongs in Rust.
//!
//! So the model gets one job: read the question and fill in [`Plan`], under a
//! schema that constrains decoding so it *cannot* produce anything else. Rust
//! turns the plan into tool calls. The model is then asked a second time to
//! write prose from the result, with no tools and no schema in sight.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Intent {
    /// What the corpus holds. Also the honest answer to "how many … do we have".
    Coverage,
    /// Counts or proportions grouped by a dimension.
    Distribution,
    /// Individual records.
    ListRecords,
    /// Align sequences with MAFFT.
    Align,
    /// Build a phylogenetic tree with FastTree or IQ-TREE.
    BuildTree,
    /// Classify uploaded or corpus sequences (Nextclade for PRRSV, BLAST/octoFLU for swIAV).
    Classify,
    /// Needs a tool chain this router does not cover (divergence screening).
    Advanced,
    /// Not a question about this corpus at all.
    Unsupported,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Plan {
    pub intent: Intent,
    #[serde(default)]
    pub pathogen: Option<String>,
    #[serde(default)]
    pub gene: Option<String>,
    #[serde(default)]
    pub states: Vec<String>,
    #[serde(default)]
    pub group_by: Vec<String>,
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub to: Option<String>,
}

/// The decoding grammar. Every field is an enum or a simple type, so the model
/// has very little room to go wrong and no room at all to produce prose.
pub fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "intent": {
                "type": "string",
                "enum": ["coverage", "distribution", "list_records", "align", "build_tree", "classify", "advanced", "unsupported"]
            },
            "pathogen": { "type": ["string", "null"], "enum": ["prrsv-1", "prrsv-2", "swiav", null] },
            "gene": { "type": ["string", "null"], "enum": ["ORF5", "HA", "NA", null] },
            "states": { "type": "array", "items": { "type": "string" } },
            "group_by": {
                "type": "array",
                "items": { "type": "string", "enum": ["state", "year", "quarter", "lineage", "host"] }
            },
            "from": { "type": ["string", "null"] },
            "to": { "type": ["string", "null"] }
        },
        "required": ["intent"]
    })
}

/// The planning prompt. Short on purpose: the previous system prompt was seven
/// numbered rules, and the model spent its entire budget reasoning about them
/// instead of answering.
pub fn prompt(corpus_summary: &str) -> String {
    format!(
        "You route questions about a swine pathogen sequence database. Reply with JSON only.\n\n\
         The database holds:\n{corpus_summary}\n\n\
         intent:\n\
         - coverage      what pathogens/genes are in the database, unfiltered 'how many <pathogen> do we have', date ranges\n\
         - distribution  any 'how many' with a state/year/host filter, 'which year / state / lineage / sublineage', or counts/percentages broken down by state, year, quarter, lineage or host\n\
         - list_records  'show me', 'list', 'find', 'get', specific sequences, accessions, strains\n\
         - align         align sequences with MAFFT\n\
         - build_tree    build a phylogenetic tree (FastTree or IQ-TREE)\n\
         - classify      identify subtype, clade, or lineage of attached/uploaded sequences or corpus sequences\n\
         - advanced      divergence screening\n\
         - unsupported   anything NOT about swine pathogens or this sequence database (coding, trivia, general chat)\n\n\
         pathogen: prrsv-2 for PRRSV or PRRSV-2, prrsv-1 for PRRSV-1, swiav for \
         swine influenza / flu / IAV. Null if unclear.\n\
         states: ONLY two-letter codes explicitly named in the question (e.g. Iowa -> [\"IA\"], Minnesota -> [\"MN\"]). Leave [] if no specific state is named.\n\
         group_by: only when the question asks for a breakdown."
    )
}

impl Plan {
    /// Picks a sensible default gene for the pathogen when the model omitted it.
    fn resolved_gene(&self, fallback: &str) -> String {
        if let Some(g) = &self.gene {
            return g.clone();
        }
        match self.pathogen.as_deref() {
            Some("swiav") => "HA".to_string(),
            Some("prrsv-1" | "prrsv-2") => "ORF5".to_string(),
            _ => fallback.to_string(),
        }
    }

    /// Maps the plan onto an MCP tool call. Returns `None` when the router
    /// cannot serve the intent, so the caller can say so rather than guessing.
    pub fn to_tool_call(&self, default_gene: &str) -> Option<(String, Value)> {
        let pathogen = self.pathogen.clone().unwrap_or_else(|| "prrsv-2".into());
        let gene = self.resolved_gene(default_gene);
        match self.intent {
            Intent::Coverage => Some((
                "corpus_coverage".into(),
                json!({ "pathogen": self.pathogen }),
            )),
            Intent::Distribution => {
                let group = if self.group_by.is_empty() {
                    vec!["state".to_string()]
                } else {
                    self.group_by.clone()
                };
                let mut args = json!({
                    "pathogen": pathogen,
                    "gene": gene,
                    "group_by": group.iter().take(2).collect::<Vec<_>>(),
                });
                self.apply_filters(&mut args);
                Some(("corpus_aggregate".into(), args))
            }
            Intent::ListRecords => {
                let mut args = json!({
                    "pathogen": pathogen,
                    "gene": gene,
                    "limit": 25,
                });
                self.apply_filters(&mut args);
                Some(("corpus_search".into(), args))
            }
            Intent::Align => Some((
                "align".into(),
                json!({
                    "pathogen": pathogen,
                    "gene": gene,
                    "accessions": [],
                }),
            )),
            Intent::BuildTree => Some((
                "build_tree".into(),
                json!({
                    "alignment_ref": "corpus",
                    "method": "fast_tree",
                    "n_sequences": 30,
                }),
            )),
            Intent::Classify => Some((
                "classify".into(),
                json!({
                    "pathogen": pathogen,
                    "gene": gene,
                    "accessions": [],
                    "country": "USA",
                }),
            )),
            Intent::Advanced | Intent::Unsupported => None,
        }
    }

    fn apply_filters(&self, args: &mut Value) {
        if !self.states.is_empty() {
            args["states"] = json!(self
                .states
                .iter()
                .map(|s| s.to_uppercase())
                .filter(|s| s.len() == 2)
                .collect::<Vec<_>>());
        }
        // Dates arrive as whatever the model wrote. Only ISO-looking values are
        // forwarded; a malformed date would be rejected by the query compiler
        // anyway, but failing here gives a better message.
        for (field, v) in [("from", &self.from), ("to", &self.to)] {
            if let Some(d) = v.as_deref().filter(|d| d.len() == 10 && d.contains('-')) {
                args[field] = json!(d);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(j: Value) -> Plan {
        serde_json::from_value(j).unwrap()
    }

    #[test]
    fn a_counting_question_becomes_coverage() {
        let p = plan(json!({"intent": "coverage", "pathogen": "prrsv-2"}));
        let (tool, args) = p.to_tool_call("ORF5").unwrap();
        assert_eq!(tool, "corpus_coverage");
        assert_eq!(args["pathogen"], "prrsv-2");
    }

    #[test]
    fn a_state_question_becomes_an_aggregate_with_a_filter() {
        let p = plan(json!({
            "intent": "distribution", "pathogen": "swiav", "gene": "HA",
            "states": ["ia"], "group_by": ["year"]
        }));
        let (tool, args) = p.to_tool_call("ORF5").unwrap();
        assert_eq!(tool, "corpus_aggregate");
        assert_eq!(args["states"][0], "IA");
        assert_eq!(args["gene"], "HA");
        assert_eq!(args["group_by"][0], "year");
    }

    #[test]
    fn group_by_is_capped_at_two_dimensions() {
        let p = plan(json!({
            "intent": "distribution",
            "group_by": ["state", "year", "lineage"]
        }));
        let (_, args) = p.to_tool_call("ORF5").unwrap();
        assert_eq!(args["group_by"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn malformed_dates_are_dropped_rather_than_forwarded() {
        let p = plan(json!({"intent": "list_records", "from": "last year", "to": "2024-01-01"}));
        let (_, args) = p.to_tool_call("ORF5").unwrap();
        assert!(args.get("from").is_none());
        assert_eq!(args["to"], "2024-01-01");
    }

    #[test]
    fn work_the_router_cannot_do_is_refused_not_guessed() {
        assert!(plan(json!({"intent": "advanced"})).to_tool_call("ORF5").is_none());
        assert!(plan(json!({"intent": "unsupported"})).to_tool_call("ORF5").is_none());
    }

    #[test]
    fn two_letter_state_codes_only() {
        let p = plan(json!({"intent": "list_records", "states": ["Iowa", "IA"]}));
        let (_, args) = p.to_tool_call("ORF5").unwrap();
        assert_eq!(args["states"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn swiav_defaults_to_ha_not_orf5() {
        let p = plan(json!({"intent": "list_records", "pathogen": "swiav"}));
        let (_, args) = p.to_tool_call("ORF5").unwrap();
        assert_eq!(args["gene"], "HA");
    }
}
