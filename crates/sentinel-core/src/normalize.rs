//! Turning GenBank free text into something you can group by.
//!
//! This is the module that decides whether "what changed in Iowa last quarter?"
//! returns a real answer or noise. GenBank `/country`, `/collection_date` and
//! `/host` qualifiers are free text with decades of drift in them. Grouping on
//! the raw strings scatters one state across a dozen keys and silently drops
//! records whose dates are year-only.
//!
//! Two rules run through everything here:
//!
//! - **Date precision is data.** A record collected "2019" is not a record
//!   collected 2019-01-01. Pretending otherwise invents a 364-day error and
//!   wrecks any trend line. Precision travels with the date.
//! - **Unparseable is not the same as absent.** Anything this module can't
//!   resolve keeps its raw string and is counted, so coverage can be reported
//!   honestly rather than quietly shrinking the denominator.

use chrono::NaiveDate;
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ---------------------------------------------------------------------------
// Dates
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DatePrecision {
    Day,
    Month,
    Year,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionDate {
    /// Earliest instant consistent with the record.
    pub lower: NaiveDate,
    /// Latest instant consistent with the record (inclusive).
    pub upper: NaiveDate,
    pub precision: DatePrecision,
    pub raw: String,
}

impl CollectionDate {
    /// Midpoint, for the cases where a point estimate is genuinely needed
    /// (TreeTime input, for instance). Callers that bucket by period should use
    /// [`Self::falls_within`] instead so that imprecise records are not
    /// assigned to a quarter they may not belong to.
    pub fn midpoint(&self) -> NaiveDate {
        let span = (self.upper - self.lower).num_days() / 2;
        self.lower + chrono::Duration::days(span)
    }

    /// `Some(true)` / `Some(false)` when the record is unambiguously in or out
    /// of the window; `None` when its precision straddles the boundary and the
    /// honest answer is "cannot tell".
    pub fn falls_within(&self, from: NaiveDate, to: NaiveDate) -> Option<bool> {
        if self.lower >= from && self.upper <= to {
            Some(true)
        } else if self.upper < from || self.lower > to {
            Some(false)
        } else {
            None
        }
    }
}

static MONTHS: Lazy<HashMap<&'static str, u32>> = Lazy::new(|| {
    [
        ("jan", 1), ("feb", 2), ("mar", 3), ("apr", 4), ("may", 5), ("jun", 6),
        ("jul", 7), ("aug", 8), ("sep", 9), ("oct", 10), ("nov", 11), ("dec", 12),
    ]
    .into_iter()
    .collect()
});

/// Parses the GenBank `/collection_date` forms seen in practice:
/// `2021-03-14`, `14-Mar-2021`, `Mar-2021`, `2021-03`, `2021`,
/// and ranges like `2019/2020` (which collapse to a year-precision span).
pub fn parse_collection_date(raw: &str) -> Option<CollectionDate> {
    let s = raw.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("missing") || s.eq_ignore_ascii_case("unknown") {
        return None;
    }

    // Ranges: take the full span, precision degrades to the coarser end.
    if let Some((a, b)) = s.split_once('/') {
        let lo = parse_collection_date(a)?;
        let hi = parse_collection_date(b)?;
        return Some(CollectionDate {
            lower: lo.lower,
            upper: hi.upper,
            precision: lo.precision.max(hi.precision),
            raw: s.to_string(),
        });
    }

    static ISO_DAY: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"^(\d{4})-(\d{1,2})-(\d{1,2})$").unwrap());
    static ISO_MONTH: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(\d{4})-(\d{1,2})$").unwrap());
    static YEAR: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(\d{4})$").unwrap());
    static DMY: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"^(\d{1,2})-([A-Za-z]{3})-(\d{4})$").unwrap());
    static MY: Lazy<Regex> = Lazy::new(|| Regex::new(r"^([A-Za-z]{3})-(\d{4})$").unwrap());

    let mk = |y: i32, m: u32, d: u32, p: DatePrecision| -> Option<CollectionDate> {
        let lower = NaiveDate::from_ymd_opt(y, m, d)?;
        let upper = match p {
            DatePrecision::Day => lower,
            DatePrecision::Month => last_day_of_month(y, m)?,
            DatePrecision::Year => NaiveDate::from_ymd_opt(y, 12, 31)?,
        };
        Some(CollectionDate { lower, upper, precision: p, raw: raw.to_string() })
    };

    if let Some(c) = ISO_DAY.captures(s) {
        return mk(c[1].parse().ok()?, c[2].parse().ok()?, c[3].parse().ok()?, DatePrecision::Day);
    }
    if let Some(c) = ISO_MONTH.captures(s) {
        return mk(c[1].parse().ok()?, c[2].parse().ok()?, 1, DatePrecision::Month);
    }
    if let Some(c) = YEAR.captures(s) {
        return mk(c[1].parse().ok()?, 1, 1, DatePrecision::Year);
    }
    if let Some(c) = DMY.captures(s) {
        let m = *MONTHS.get(c[2].to_ascii_lowercase().as_str())?;
        return mk(c[3].parse().ok()?, m, c[1].parse().ok()?, DatePrecision::Day);
    }
    if let Some(c) = MY.captures(s) {
        let m = *MONTHS.get(c[1].to_ascii_lowercase().as_str())?;
        return mk(c[2].parse().ok()?, m, 1, DatePrecision::Month);
    }
    None
}

fn last_day_of_month(y: i32, m: u32) -> Option<NaiveDate> {
    let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    Some(NaiveDate::from_ymd_opt(ny, nm, 1)? - chrono::Duration::days(1))
}

// ---------------------------------------------------------------------------
// Geography
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Geography {
    pub country: Option<String>,
    /// Two-letter USPS code when the record resolves to a US state.
    pub admin1_code: Option<String>,
    pub admin1_name: Option<String>,
    pub raw: String,
    pub confidence: GeoConfidence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GeoConfidence {
    /// Country and first-level division both resolved.
    Exact,
    /// Country resolved, division absent or unrecognised.
    CountryOnly,
    /// Nothing resolved; raw string preserved.
    Unresolved,
}

static US_STATES: Lazy<HashMap<String, (&'static str, &'static str)>> = Lazy::new(|| {
    // Keys are lowercased so that "Iowa", "iowa", "IA" and "ia" all land on the
    // same entry; both the full name and the postal code are indexed.
    let pairs: &[(&str, &str)] = &[
        ("alabama", "AL"), ("alaska", "AK"), ("arizona", "AZ"), ("arkansas", "AR"),
        ("california", "CA"), ("colorado", "CO"), ("connecticut", "CT"), ("delaware", "DE"),
        ("florida", "FL"), ("georgia", "GA"), ("hawaii", "HI"), ("idaho", "ID"),
        ("illinois", "IL"), ("indiana", "IN"), ("iowa", "IA"), ("kansas", "KS"),
        ("kentucky", "KY"), ("louisiana", "LA"), ("maine", "ME"), ("maryland", "MD"),
        ("massachusetts", "MA"), ("michigan", "MI"), ("minnesota", "MN"), ("mississippi", "MS"),
        ("missouri", "MO"), ("montana", "MT"), ("nebraska", "NE"), ("nevada", "NV"),
        ("new hampshire", "NH"), ("new jersey", "NJ"), ("new mexico", "NM"), ("new york", "NY"),
        ("north carolina", "NC"), ("north dakota", "ND"), ("ohio", "OH"), ("oklahoma", "OK"),
        ("oregon", "OR"), ("pennsylvania", "PA"), ("rhode island", "RI"),
        ("south carolina", "SC"), ("south dakota", "SD"), ("tennessee", "TN"), ("texas", "TX"),
        ("utah", "UT"), ("vermont", "VT"), ("virginia", "VA"), ("washington", "WA"),
        ("west virginia", "WV"), ("wisconsin", "WI"), ("wyoming", "WY"),
    ];
    let mut m = HashMap::new();
    for (name, code) in pairs {
        m.insert((*name).to_string(), (*code, *name));
        m.insert(code.to_ascii_lowercase(), (*code, *name));
    }
    m
});

/// Normalises `/country` (and the newer `/geo_loc_name`) qualifiers.
///
/// Handles `USA: Iowa`, `USA:IA`, `USA: Iowa, Story County`, `Iowa, USA`,
/// and bare `USA`.
pub fn normalize_geography(raw: &str) -> Geography {
    let s = raw.trim();
    let unresolved = |raw: &str| Geography {
        country: None,
        admin1_code: None,
        admin1_name: None,
        raw: raw.to_string(),
        confidence: GeoConfidence::Unresolved,
    };
    if s.is_empty() {
        return unresolved(s);
    }

    // Split on the GenBank "Country: subdivision" convention first; fall back to
    // comma-separated forms, which appear reversed ("Iowa, USA").
    let (country_part, sub_part) = match s.split_once(':') {
        Some((c, rest)) => (c.trim().to_string(), Some(rest.trim().to_string())),
        None => match s.rsplit_once(',') {
            Some((sub, c)) => (c.trim().to_string(), Some(sub.trim().to_string())),
            None => (s.to_string(), None),
        },
    };

    let country = canonical_country(&country_part);
    let Some(country) = country else {
        return unresolved(s);
    };

    // Only the first comma-delimited field of the subdivision is a state; the
    // rest is county/city detail that would otherwise fragment the grouping key.
    let admin1 = sub_part
        .as_deref()
        .map(|sub| sub.split(',').next().unwrap_or(sub).trim())
        .filter(|sub| !sub.is_empty());

    if country == "USA" {
        if let Some(found) = admin1.and_then(|a| US_STATES.get(&a.to_ascii_lowercase())) {
            return Geography {
                country: Some(country),
                admin1_code: Some(found.0.to_string()),
                admin1_name: Some(title_case(found.1)),
                raw: s.to_string(),
                confidence: GeoConfidence::Exact,
            };
        }
    }

    Geography {
        country: Some(country),
        admin1_code: None,
        admin1_name: admin1.map(|a| a.to_string()),
        raw: s.to_string(),
        confidence: if admin1.is_some() {
            GeoConfidence::Exact
        } else {
            GeoConfidence::CountryOnly
        },
    }
}

fn canonical_country(s: &str) -> Option<String> {
    let k = s.trim().to_ascii_lowercase();
    let c = match k.as_str() {
        "usa" | "us" | "united states" | "united states of america" => "USA",
        "uk" | "united kingdom" | "great britain" => "United Kingdom",
        "south korea" | "republic of korea" | "korea, republic of" => "South Korea",
        "viet nam" | "vietnam" => "Vietnam",
        "" => return None,
        other => {
            // Unknown-but-plausible country names are kept rather than dropped,
            // so that non-US surveillance still groups correctly.
            return Some(title_case(other));
        }
    };
    Some(c.to_string())
}

fn title_case(s: &str) -> String {
    s.split_whitespace()
        .map(|w| {
            let mut ch = w.chars();
            match ch.next() {
                Some(f) => f.to_uppercase().collect::<String>() + &ch.as_str().to_lowercase(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

// ---------------------------------------------------------------------------
// Host
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Host {
    Swine,
    Human,
    Avian,
    Other,
    Unknown,
}

/// Host matters for more than tidiness: a human-host sequence sitting in a swine
/// cohort is a variant-infection record, and averaging it into "swine diversity"
/// both corrupts the denominator and buries the single most notable record.
pub fn normalize_host(raw: &str) -> Host {
    let k = raw.trim().to_ascii_lowercase();
    if k.is_empty() {
        return Host::Unknown;
    }
    const SWINE: &[&str] = &["sus scrofa", "swine", "pig", "porcine", "piglet", "sow", "boar"];
    const HUMAN: &[&str] = &["homo sapiens", "human"];
    const AVIAN: &[&str] = &["avian", "gallus", "anas", "turkey", "duck", "chicken"];
    if SWINE.iter().any(|p| k.contains(p)) {
        Host::Swine
    } else if HUMAN.iter().any(|p| k.contains(p)) {
        Host::Human
    } else if AVIAN.iter().any(|p| k.contains(p)) {
        Host::Avian
    } else {
        Host::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_precision_is_preserved_not_invented() {
        let y = parse_collection_date("2019").unwrap();
        assert_eq!(y.precision, DatePrecision::Year);
        assert_eq!(y.lower, NaiveDate::from_ymd_opt(2019, 1, 1).unwrap());
        assert_eq!(y.upper, NaiveDate::from_ymd_opt(2019, 12, 31).unwrap());

        let m = parse_collection_date("Feb-2020").unwrap();
        assert_eq!(m.precision, DatePrecision::Month);
        // 2020 is a leap year; the month end must be computed, not assumed.
        assert_eq!(m.upper, NaiveDate::from_ymd_opt(2020, 2, 29).unwrap());
    }

    #[test]
    fn genbank_date_dialects_all_parse() {
        for s in ["2021-03-14", "14-Mar-2021"] {
            let d = parse_collection_date(s).unwrap();
            assert_eq!(d.lower, NaiveDate::from_ymd_opt(2021, 3, 14).unwrap());
            assert_eq!(d.precision, DatePrecision::Day);
        }
    }

    #[test]
    fn straddling_records_report_uncertainty_rather_than_guessing() {
        let q1 = NaiveDate::from_ymd_opt(2019, 1, 1).unwrap();
        let q1_end = NaiveDate::from_ymd_opt(2019, 3, 31).unwrap();
        // A year-precision 2019 record may or may not be Q1 — it must not be
        // silently counted either way.
        assert_eq!(parse_collection_date("2019").unwrap().falls_within(q1, q1_end), None);
        assert_eq!(
            parse_collection_date("2019-02-10").unwrap().falls_within(q1, q1_end),
            Some(true)
        );
        assert_eq!(
            parse_collection_date("2019-09-10").unwrap().falls_within(q1, q1_end),
            Some(false)
        );
    }

    #[test]
    fn one_state_does_not_become_four_grouping_keys() {
        let variants = ["USA: Iowa", "USA:IA", "Iowa, USA", "USA: Iowa, Story County"];
        for v in variants {
            let g = normalize_geography(v);
            assert_eq!(g.admin1_code.as_deref(), Some("IA"), "failed on {v}");
            assert_eq!(g.country.as_deref(), Some("USA"));
        }
    }

    #[test]
    fn unresolvable_geography_keeps_its_raw_string() {
        let g = normalize_geography("");
        assert_eq!(g.confidence, GeoConfidence::Unresolved);
        let g = normalize_geography("USA");
        assert_eq!(g.confidence, GeoConfidence::CountryOnly);
    }

    #[test]
    fn host_vocabulary_collapses() {
        assert_eq!(normalize_host("Sus scrofa domesticus"), Host::Swine);
        assert_eq!(normalize_host("swine; lung"), Host::Swine);
        assert_eq!(normalize_host("Homo sapiens"), Host::Human);
        assert_eq!(normalize_host(""), Host::Unknown);
    }
}
