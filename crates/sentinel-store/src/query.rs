//! A validated query DSL, and the compiler that turns it into parameterised SQL.
//!
//! ## Why not just let the model write SQL?
//!
//! Two reasons, and the second is the one that matters more.
//!
//! The obvious one is injection: a model that writes SQL against a database it
//! can also write to is a hazard, however good the prompt.
//!
//! The real one is that free-form SQL is unauditable. A surveillance number that
//! a lab director acts on has to be explicable — "this is the count of
//! analysis-grade ORF5 records from Iowa with day-precision dates in Q3" — and
//! it has to be identical next week. A closed DSL gives every answer a canonical
//! form that can be printed next to the number, cached by hash, and diffed
//! between runs. Generated SQL gives you a different string every time.
//!
//! So the model fills in a [`CorpusQuery`], the compiler validates it, and only
//! then does SQL exist.

use serde::{Deserialize, Serialize};
use crate::{Result, StoreError};
use chrono::NaiveDate;

/// How to treat records whose collection date is too imprecise to assign to the
/// requested window. This is a real decision with no safe default, so it is
/// explicit in every query and reported in every result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImpreciseDates {
    /// Count only records whose date range sits entirely inside the window.
    /// Undercounts, but never misattributes. The default.
    Exclude,
    /// Include them and report them separately so the reader can judge.
    ReportSeparately,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Dimension {
    Lineage,
    ParentLineage,
    State,
    Country,
    Host,
    Year,
    Quarter,
    Month,
    Rflp,
    Segment,
}

impl Dimension {
    /// The SQL expression for this dimension. Fixed strings only — no caller
    /// input reaches this function, which is what makes the compiler safe.
    fn sql(&self) -> &'static str {
        match self {
            Self::Lineage => "classification_label",
            Self::ParentLineage => "classification_parent",
            Self::State => "admin1_code",
            Self::Country => "country",
            Self::Host => "host",
            Self::Year => "CAST(year(collected_lower) AS VARCHAR)",
            Self::Quarter => {
                "CAST(year(collected_lower) AS VARCHAR) || '-Q' || CAST(quarter(collected_lower) AS VARCHAR)"
            }
            Self::Month => "strftime(collected_lower, '%Y-%m')",
            Self::Rflp => "rflp",
            Self::Segment => "segment_name",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Lineage => "lineage",
            Self::ParentLineage => "parent_lineage",
            Self::State => "state",
            Self::Country => "country",
            Self::Host => "host",
            Self::Year => "year",
            Self::Quarter => "quarter",
            Self::Month => "month",
            Self::Rflp => "rflp",
            Self::Segment => "segment",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CorpusQuery {
    /// `prrsv-2`, `prrsv-1` or `swiav`.
    pub pathogen: String,
    /// `ORF5`, `HA`, `PB2`, ...
    pub gene: String,
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
    /// Two-letter USPS codes.
    #[serde(default)]
    pub states: Vec<String>,
    #[serde(default)]
    pub countries: Vec<String>,
    /// Lineage or clade labels, matched exactly against the stored label or its
    /// parent, so `L1` selects `L1C.5` as well.
    #[serde(default)]
    pub lineages: Vec<String>,
    #[serde(default)]
    pub hosts: Vec<String>,
    /// Exclude records that fail QC. Defaults to true: frequency statistics
    /// computed over junk sequences are worse than no statistics.
    #[serde(default = "default_true")]
    pub analysis_grade_only: bool,
    /// Collapse identical sequences submitted under multiple accessions.
    /// Defaults to true, because duplicate submissions otherwise inflate
    /// whichever lineage happens to be sequenced most heavily.
    #[serde(default = "default_true")]
    pub deduplicate: bool,
    #[serde(default = "default_imprecise")]
    pub imprecise_dates: ImpreciseDates,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

fn default_true() -> bool { true }
fn default_limit() -> usize { 1000 }
fn default_imprecise() -> ImpreciseDates { ImpreciseDates::Exclude }

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AggregateQuery {
    #[serde(flatten)]
    pub filter: CorpusQuery,
    /// At most two dimensions; beyond that the result is a spreadsheet, not an
    /// answer, and the caller should ask a narrower question.
    pub group_by: Vec<Dimension>,
    /// Also return each group's share of the total.
    #[serde(default = "default_true")]
    pub include_proportion: bool,
}

/// SQL plus its bound parameters. Nothing here is ever string-interpolated from
/// user input.
#[derive(Debug, Clone, PartialEq)]
pub struct CompiledQuery {
    pub sql: String,
    pub params: Vec<Param>,
    /// Stable one-line description of exactly what was asked, printed alongside
    /// every number and used as the cache key.
    pub canonical: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Param {
    Text(String),
    Int(i64),
    Date(NaiveDate),
}

const MAX_LIMIT: usize = 50_000;
const MAX_IN_LIST: usize = 100;
const MAX_GROUP_DIMS: usize = 2;

const KNOWN_PATHOGENS: &[&str] = &["prrsv-1", "prrsv-2", "swiav"];
const KNOWN_GENES: &[&str] =
    &["ORF5", "ORF7", "NSP2", "HA", "NA", "PB2", "PB1", "PA", "NP", "MP", "NS"];
const KNOWN_HOSTS: &[&str] = &["swine", "human", "avian", "other", "unknown"];

impl CorpusQuery {
    fn validate(&self) -> Result<()> {
        let p = self.pathogen.to_ascii_lowercase();
        if !KNOWN_PATHOGENS.contains(&p.as_str()) {
            return Err(StoreError::InvalidQuery(format!(
                "unknown pathogen {:?}; expected one of {}",
                self.pathogen,
                KNOWN_PATHOGENS.join(", ")
            )));
        }
        let g = self.gene.to_ascii_uppercase();
        if !KNOWN_GENES.contains(&g.as_str()) {
            return Err(StoreError::InvalidQuery(format!(
                "unknown gene {:?}; expected one of {}",
                self.gene,
                KNOWN_GENES.join(", ")
            )));
        }
        if let (Some(a), Some(b)) = (self.from, self.to) {
            if a > b {
                return Err(StoreError::InvalidQuery(format!(
                    "date range starts after it ends ({a} > {b})"
                )));
            }
        }
        for s in &self.states {
            if s.len() != 2 || !s.bytes().all(|b| b.is_ascii_alphabetic()) {
                return Err(StoreError::InvalidQuery(format!(
                    "state {s:?} is not a two-letter code"
                )));
            }
        }
        for h in &self.hosts {
            if !KNOWN_HOSTS.contains(&h.to_ascii_lowercase().as_str()) {
                return Err(StoreError::InvalidQuery(format!("unknown host {h:?}")));
            }
        }
        for l in &self.lineages {
            // Lineage labels are alphanumerics, dots and hyphens. Anything else
            // is either a typo or an attempt at something else.
            if l.is_empty()
                || l.len() > 32
                || !l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
            {
                return Err(StoreError::InvalidQuery(format!(
                    "lineage label {l:?} contains characters that are not valid in a label"
                )));
            }
        }
        for list @ (name, n) in [
            ("states", self.states.len()),
            ("countries", self.countries.len()),
            ("lineages", self.lineages.len()),
        ] {
            let _ = list;
            if n > MAX_IN_LIST {
                return Err(StoreError::InvalidQuery(format!(
                    "{name} list has {n} entries (limit {MAX_IN_LIST})"
                )));
            }
        }
        if self.limit == 0 || self.limit > MAX_LIMIT {
            return Err(StoreError::InvalidQuery(format!(
                "limit must be between 1 and {MAX_LIMIT}"
            )));
        }
        Ok(())
    }

    fn where_clause(&self, params: &mut Vec<Param>) -> String {
        let mut c: Vec<String> = Vec::new();

        params.push(Param::Text(self.pathogen.to_ascii_lowercase()));
        c.push(format!("pathogen = ${}", params.len()));
        params.push(Param::Text(self.gene.to_ascii_uppercase()));
        c.push(format!("segment_name = ${}", params.len()));

        if let Some(from) = self.from {
            params.push(Param::Date(from));
            let col = match self.imprecise_dates {
                // Requiring the *lower* bound to be past the window start is
                // what excludes a year-precision record from a Q3 question.
                ImpreciseDates::Exclude => "collected_lower",
                ImpreciseDates::ReportSeparately => "collected_upper",
            };
            c.push(format!("{col} >= ${}", params.len()));
        }
        if let Some(to) = self.to {
            params.push(Param::Date(to));
            let col = match self.imprecise_dates {
                ImpreciseDates::Exclude => "collected_upper",
                ImpreciseDates::ReportSeparately => "collected_lower",
            };
            c.push(format!("{col} <= ${}", params.len()));
        }

        push_in(&mut c, params, "admin1_code", &self.states, true);
        push_in(&mut c, params, "country", &self.countries, false);
        push_in(&mut c, params, "host", &self.hosts, true);

        if !self.lineages.is_empty() {
            let mut alts = Vec::new();
            for l in &self.lineages {
                params.push(Param::Text(l.clone()));
                let i = params.len();
                alts.push(format!(
                    "(classification_label = ${i} OR classification_parent = ${i})"
                ));
            }
            c.push(format!("({})", alts.join(" OR ")));
        }

        if self.analysis_grade_only {
            c.push("analysis_grade = TRUE".into());
        }
        c.join(" AND ")
    }

    /// The exact question, in one reproducible line.
    pub fn canonical(&self) -> String {
        let mut p = vec![
            format!("pathogen={}", self.pathogen.to_ascii_lowercase()),
            format!("gene={}", self.gene.to_ascii_uppercase()),
        ];
        if let Some(f) = self.from { p.push(format!("from={f}")); }
        if let Some(t) = self.to { p.push(format!("to={t}")); }
        let mut add = |name: &str, v: &[String]| {
            if !v.is_empty() {
                let mut s: Vec<String> = v.iter().map(|x| x.to_ascii_uppercase()).collect();
                s.sort();
                p.push(format!("{name}={}", s.join("|")));
            }
        };
        add("states", &self.states);
        add("countries", &self.countries);
        add("lineages", &self.lineages);
        add("hosts", &self.hosts);
        p.push(format!("qc={}", self.analysis_grade_only));
        p.push(format!("dedup={}", self.deduplicate));
        p.push(format!("imprecise={:?}", self.imprecise_dates).to_lowercase());
        p.join(" ")
    }

    pub fn compile(&self) -> Result<CompiledQuery> {
        self.validate()?;
        let mut params = Vec::new();
        let where_sql = self.where_clause(&mut params);
        params.push(Param::Int(self.limit as i64));
        let cols = "accession, strain_name, \
             CAST(collected_lower AS VARCHAR) AS collected_lower, \
             CAST(collected_upper AS VARCHAR) AS collected_upper, \
             date_precision, country, admin1_code, host, classification_label, \
             classification_parent, classification_support, rflp, length, analysis_grade";
        let sql = if self.deduplicate {
            format!(
                "SELECT {cols} FROM (\
                 SELECT DISTINCT ON (sequence_hash) * FROM sequences \
                 WHERE {where_sql} ORDER BY sequence_hash, collected_lower DESC NULLS LAST\
                 ) AS d ORDER BY collected_lower DESC NULLS LAST LIMIT ${}",
                params.len()
            )
        } else {
            format!(
                "SELECT {cols} FROM sequences WHERE {where_sql} \
                 ORDER BY collected_lower DESC NULLS LAST LIMIT ${}",
                params.len()
            )
        };
        Ok(CompiledQuery { sql, params, canonical: self.canonical() })
    }
}

fn push_in(
    clauses: &mut Vec<String>,
    params: &mut Vec<Param>,
    column: &str,
    values: &[String],
    upper: bool,
) {
    if values.is_empty() {
        return;
    }
    let mut holes = Vec::new();
    for v in values {
        params.push(Param::Text(if upper {
            v.to_ascii_uppercase()
        } else {
            v.clone()
        }));
        holes.push(format!("${}", params.len()));
    }
    clauses.push(format!("{column} IN ({})", holes.join(", ")));
}

impl AggregateQuery {
    pub fn compile(&self) -> Result<CompiledQuery> {
        self.filter.validate()?;
        if self.group_by.is_empty() {
            return Err(StoreError::InvalidQuery("group_by must name at least one dimension".into()));
        }
        if self.group_by.len() > MAX_GROUP_DIMS {
            return Err(StoreError::InvalidQuery(format!(
                "group_by has {} dimensions (limit {MAX_GROUP_DIMS}); ask a narrower question",
                self.group_by.len()
            )));
        }

        let mut params = Vec::new();
        let where_sql = self.filter.where_clause(&mut params);

        let selects: Vec<String> = self
            .group_by
            .iter()
            .map(|d| format!("{} AS {}", d.sql(), d.label()))
            .collect();
        let groups: Vec<String> = (1..=self.group_by.len()).map(|i| i.to_string()).collect();

        // Deduplication has to happen before counting, or a lineage sequenced
        // ten times from one outbreak outranks one sequenced once from ten farms.
        let base = if self.filter.deduplicate {
            format!(
                "(SELECT DISTINCT ON (sequence_hash) * FROM sequences WHERE {where_sql})"
            )
        } else {
            format!("(SELECT * FROM sequences WHERE {where_sql})")
        };

        let proportion = if self.include_proportion {
            ", COUNT(*) * 1.0 / SUM(COUNT(*)) OVER () AS proportion"
        } else {
            ""
        };

        let sql = format!(
            "SELECT {}, COUNT(*) AS n{proportion} FROM {base} AS s \
             GROUP BY {} ORDER BY n DESC",
            selects.join(", "),
            groups.join(", ")
        );

        let dims: Vec<&str> = self.group_by.iter().map(|d| d.label()).collect();
        Ok(CompiledQuery {
            sql,
            params,
            canonical: format!("{} group_by={}", self.filter.canonical(), dims.join(",")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> CorpusQuery {
        CorpusQuery {
            pathogen: "prrsv-2".into(),
            gene: "ORF5".into(),
            from: None,
            to: None,
            states: vec![],
            countries: vec![],
            lineages: vec![],
            hosts: vec![],
            analysis_grade_only: true,
            deduplicate: true,
            imprecise_dates: ImpreciseDates::Exclude,
            limit: 100,
        }
    }

    #[test]
    fn no_user_text_is_interpolated_into_sql() {
        let mut q = base();
        q.states = vec!["IA".into()];
        q.lineages = vec!["L1C.5".into()];
        let c = q.compile().unwrap();
        assert!(!c.sql.contains("IA"), "state leaked into SQL text: {}", c.sql);
        assert!(!c.sql.contains("L1C"), "lineage leaked into SQL text: {}", c.sql);
        assert!(c.params.contains(&Param::Text("IA".into())));
        assert!(c.params.contains(&Param::Text("L1C.5".into())));
    }

    #[test]
    fn injection_attempts_are_rejected_before_sql_exists() {
        let mut q = base();
        q.lineages = vec!["L1'; DROP TABLE sequences;--".into()];
        assert!(q.compile().is_err());

        let mut q = base();
        q.states = vec!["IA; DELETE FROM sequences".into()];
        assert!(q.compile().is_err());

        let mut q = base();
        q.pathogen = "sequences UNION SELECT".into();
        assert!(q.compile().is_err());
    }

    #[test]
    fn unknown_vocabulary_is_rejected_with_a_useful_message() {
        let mut q = base();
        q.gene = "ORF99".into();
        let e = q.compile().unwrap_err().to_string();
        assert!(e.contains("ORF99") && e.contains("ORF5"), "{e}");
    }

    #[test]
    fn backwards_date_ranges_are_caught() {
        let mut q = base();
        q.from = NaiveDate::from_ymd_opt(2024, 6, 1);
        q.to = NaiveDate::from_ymd_opt(2024, 1, 1);
        assert!(q.compile().is_err());
    }

    #[test]
    fn imprecise_date_policy_changes_the_comparison_columns() {
        let mut strict = base();
        strict.from = NaiveDate::from_ymd_opt(2024, 1, 1);
        strict.to = NaiveDate::from_ymd_opt(2024, 3, 31);
        let strict_sql = strict.compile().unwrap().sql;

        let mut loose = strict.clone();
        loose.imprecise_dates = ImpreciseDates::ReportSeparately;
        let loose_sql = loose.compile().unwrap().sql;

        assert!(strict_sql.contains("collected_lower >="));
        assert!(loose_sql.contains("collected_upper >="));
        assert_ne!(strict_sql, loose_sql);
    }

    #[test]
    fn canonical_form_is_stable_under_reordering() {
        let mut a = base();
        a.states = vec!["IA".into(), "MN".into()];
        let mut b = base();
        b.states = vec!["mn".into(), "ia".into()];
        assert_eq!(a.compile().unwrap().canonical, b.compile().unwrap().canonical);
    }

    #[test]
    fn parent_lineage_matching_selects_children() {
        let mut q = base();
        q.lineages = vec!["L1".into()];
        let sql = q.compile().unwrap().sql;
        assert!(sql.contains("classification_parent = $"));
        assert!(sql.contains("classification_label = $"));
    }

    #[test]
    fn aggregation_deduplicates_before_counting() {
        let agg = AggregateQuery {
            filter: base(),
            group_by: vec![Dimension::Lineage, Dimension::Quarter],
            include_proportion: true,
        };
        let c = agg.compile().unwrap();
        assert!(c.sql.contains("DISTINCT ON (sequence_hash)"));
        let dedup_at = c.sql.find("DISTINCT ON").unwrap();
        let count_at = c.sql.find("COUNT(*)").unwrap();
        assert!(count_at < dedup_at || c.sql[..dedup_at].contains("COUNT"),
                "dedup must be in the subquery feeding the count");
        assert!(c.sql.contains("proportion"));
    }

    #[test]
    fn too_many_group_dimensions_is_refused() {
        let agg = AggregateQuery {
            filter: base(),
            group_by: vec![Dimension::Lineage, Dimension::State, Dimension::Quarter],
            include_proportion: false,
        };
        assert!(agg.compile().is_err());
    }

    #[test]
    fn limits_are_bounded() {
        let mut q = base();
        q.limit = 10_000_000;
        assert!(q.compile().is_err());
        q.limit = 0;
        assert!(q.compile().is_err());
    }
}
