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
//! normalises and turns the plan into tool calls. The model is then asked a
//! second time to write prose from the result, with no tools and no schema in
//! sight.

use chrono::{Datelike, NaiveDate};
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
pub fn prompt(corpus_summary: &str, today: &str) -> String {
    format!(
        "You route questions about a swine pathogen sequence database. Reply with JSON only.\n         Today's date is {today}.\n\n         The database holds:\n{corpus_summary}\n\n         intent:\n         - coverage      what pathogens/genes are in the database, unfiltered 'how many <pathogen> do we have', date ranges\n         - distribution  any 'how many' with a state/year/host filter, 'which year / state / lineage / sublineage', trends ('gained ground', 'what changed'), or counts/percentages broken down by state, year, quarter, lineage or host\n         - list_records  'show me', 'list', 'find', 'get', specific sequences, accessions, strains\n         - align         align sequences with MAFFT\n         - build_tree    build a phylogenetic tree (FastTree or IQ-TREE)\n         - classify      identify subtype, clade, or lineage of attached/uploaded sequences or corpus sequences\n         - advanced      divergence screening\n         - unsupported   anything NOT about swine pathogens or this sequence database (coding, trivia, general chat)\n\n         pathogen: prrsv-2 for PRRSV or PRRSV-2, prrsv-1 for PRRSV-1, swiav for          swine influenza / flu / IAV. Null if unclear.\n         states: ONLY two-letter codes explicitly named in the question (e.g. Iowa -> [\"IA\"], Minnesota -> [\"MN\"]). Leave [] if no specific state is named.\n         group_by: 1-2 dimensions from [\"lineage\", \"year\", \"quarter\", \"state\", \"host\"].          Include \"lineage\" whenever asking about lineages/sublineages/clades/subtypes.          For year-over-year change ('gained ground', 'increased', 'trend this year'), use [\"year\", \"lineage\"] and set `from` to the start of the previous year.          For quarterly change ('since last quarter'), use [\"quarter\", \"lineage\"] and set `from` to the start of the previous quarter.          Never group only by \"state\" when already filtering to a single state unless asking for a single total count.\n         from / to: ISO YYYY-MM-DD dates when a time window is implied; null otherwise."
    )
}

fn normalize_date(raw: &str, is_end: bool) -> Option<String> {
    let s = raw.trim();
    if s.len() == 10 && s.as_bytes()[4] == b'-' && s.as_bytes()[7] == b'-' {
        return NaiveDate::parse_from_str(s, "%Y-%m-%d")
            .ok()
            .map(|d| d.format("%Y-%m-%d").to_string());
    }
    if s.len() == 4 && s.chars().all(|c| c.is_ascii_digit()) {
        return Some(if is_end {
            format!("{s}-12-31")
        } else {
            format!("{s}-01-01")
        });
    }
    if s.len() == 7 && s.as_bytes()[4] == b'-' {
        let yr: i32 = s[0..4].parse().ok()?;
        let mo: u32 = s[5..7].parse().ok()?;
        if !(1..=12).contains(&mo) {
            return None;
        }
        if !is_end {
            return Some(format!("{yr:04}-{mo:02}-01"));
        }
        let next = if mo == 12 {
            NaiveDate::from_ymd_opt(yr + 1, 1, 1)?
        } else {
            NaiveDate::from_ymd_opt(yr, mo + 1, 1)?
        };
        let last = next.pred_opt()?;
        return Some(last.format("%Y-%m-%d").to_string());
    }
    None
}

fn start_of_prev_quarter(today: NaiveDate) -> NaiveDate {
    let q_start_month = ((today.month() - 1) / 3) * 3 + 1;
    let (yr, mo) = if q_start_month == 1 {
        (today.year() - 1, 10)
    } else {
        (today.year(), q_start_month - 3)
    };
    NaiveDate::from_ymd_opt(yr, mo, 1).unwrap_or(today)
}

impl Plan {
    /// Picks a sensible default gene for the pathogen when the model left
    /// `gene` null (or returned an incompatible default).
    pub fn resolved_gene(&self, default_gene: &str) -> String {
        let pat = self.pathogen.as_deref().unwrap_or("prrsv-2");
        if let Some(g) = &self.gene {
            return g.clone();
        }
        match pat {
            "swiav" => "HA".to_string(),
            "prrsv-1" | "prrsv-2" => "ORF5".to_string(),
            _ => default_gene.to_string(),
        }
    }

    /// Deterministic post-processing guardrails so small or fast models cannot
    /// drop partial dates or collapse lineage/trend questions into a single
    /// state-total row.
    pub fn normalize(&mut self, question: &str, today: NaiveDate) {
        self.from = self.from.as_deref().and_then(|d| normalize_date(d, false));
        self.to = self.to.as_deref().and_then(|d| normalize_date(d, true));

        if self.intent != Intent::Distribution {
            return;
        }

        let q = question.to_ascii_lowercase();
        let asks_lineage = [
            "lineage",
            "sublineage",
            "clade",
            "subtype",
            "dominant",
            "most common",
            "top ",
        ]
        .iter()
        .any(|k| q.contains(k));
        let asks_change = [
            "gained ground",
            "gaining ground",
            "increased",
            "increasing",
            "decreased",
            "declined",
            "what changed",
            "changed in",
            "changes in",
            "trend",
            "shifted",
            "emerging",
            "compare",
            " vs ",
            "over time",
        ]
        .iter()
        .any(|k| q.contains(k));
        let asks_quarter = q.contains("quarter") || q.contains("q1") || q.contains("q2") || q.contains("q3") || q.contains("q4");
        let asks_this_year = q.contains("this year");

        let only_state_or_empty = self.group_by.is_empty()
            || (self.group_by.len() == 1 && self.group_by[0] == "state");

        if asks_change {
            if asks_quarter {
                self.group_by = vec!["quarter".into(), "lineage".into()];
            } else {
                self.group_by = vec!["year".into(), "lineage".into()];
            }
        } else if asks_lineage && only_state_or_empty {
            self.group_by = vec!["lineage".into()];
        }

        // Ensure a sensible `from` window for relative-time / trend questions
        // so DuckDB doesn't sum 24 years of history when asked about "this year"
        // or "since last quarter".
        if self.from.is_none() {
            if asks_quarter {
                let start = start_of_prev_quarter(today);
                self.from = Some(start.format("%Y-%m-%d").to_string());
            } else if asks_change && (asks_this_year || self.to.is_some()) {
                self.from = Some(format!("{}-01-01", today.year() - 1));
            } else if asks_this_year {
                self.from = Some(format!("{}-01-01", today.year()));
            }
        } else if asks_change && asks_this_year {
            // If the model set `from` to Jan 1 of the current year, widen it by
            // one year so the narrator can compare previous year vs current year.
            let cur_jan1 = format!("{}-01-01", today.year());
            if self.from.as_deref() == Some(cur_jan1.as_str()) {
                self.from = Some(format!("{}-01-01", today.year() - 1));
            }
        }
    }

    /// Turns a routed plan into the single MCP tool call that answers it.
    /// `None` means there is no tool to run (unsupported or not yet wired).
    pub fn to_tool_call(&self, default_gene: &str) -> Option<(String, Value)> {
        let pathogen = self.pathogen.as_deref().unwrap_or("prrsv-2");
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
        for (field, v, is_end) in [
            ("from", &self.from, false),
            ("to", &self.to, true),
        ] {
            if let Some(d) = v.as_deref().and_then(|raw| normalize_date(raw, is_end)) {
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

    fn dec_2026() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 20).unwrap()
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
    fn partial_year_and_month_dates_are_normalized() {
        let mut p = plan(json!({"intent": "list_records", "from": "2026", "to": "2026-02"}));
        p.normalize("list 2026 sequences", dec_2026());
        let (_, args) = p.to_tool_call("ORF5").unwrap();
        assert_eq!(args["from"], "2026-01-01");
        assert_eq!(args["to"], "2026-02-28");
    }

    #[test]
    fn gained_ground_in_iowa_this_year_groups_by_year_and_lineage() {
        // Simulates the exact broken LLM output where group_by=["state"] and from=null.
        let mut p = plan(json!({
            "intent": "distribution",
            "pathogen": "prrsv-2",
            "gene": "ORF5",
            "states": ["IA"],
            "group_by": ["state"],
            "to": "2026-12-31"
        }));
        p.normalize("Which PRRSV-2 sublineages gained ground in Iowa this year?", dec_2026());
        let (_, args) = p.to_tool_call("ORF5").unwrap();
        assert_eq!(args["group_by"], json!(["year", "lineage"]));
        assert_eq!(args["from"], "2025-01-01");
        assert_eq!(args["states"], json!(["IA"]));
    }

    #[test]
    fn what_changed_since_last_quarter_groups_by_quarter_and_lineage() {
        let mut p = plan(json!({
            "intent": "distribution",
            "pathogen": "prrsv-2",
            "states": ["MN"],
            "group_by": []
        }));
        p.normalize("What changed in Minnesota since last quarter?", dec_2026());
        let (_, args) = p.to_tool_call("ORF5").unwrap();
        assert_eq!(args["group_by"], json!(["quarter", "lineage"]));
        assert_eq!(args["from"], "2026-07-01");
        assert_eq!(args["states"], json!(["MN"]));
    }

    #[test]
    fn simple_state_count_stays_grouped_by_state() {
        let mut p = plan(json!({
            "intent": "distribution",
            "pathogen": "prrsv-2",
            "states": ["MN"],
            "group_by": ["state"]
        }));
        p.normalize("How many PRRSV sequences do we have from Minnesota?", dec_2026());
        let (_, args) = p.to_tool_call("ORF5").unwrap();
        assert_eq!(args["group_by"], json!(["state"]));
        assert!(args.get("from").is_none());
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
