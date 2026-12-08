use std::fmt;

/// The heading slug: lowercase alphanumeric words joined by `-`.
pub fn slug(value: &str) -> String {
    value
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join("-")
}

/// The H2 sections an active decision holds, in this order.
pub const DECISION_SECTIONS: [&str; 3] = ["Context", "Decision", "Consequences"];

/// The prefix of every decision identifier.
pub const DECISION_PREFIX: &str = "DEC-";

/// The id of the decision index note (`README.md`).
pub const DECISION_INDEX_ID: &str = "DEC-README";

/// A decision id: `DEC-YYYYMMDD-slug`, in a file named `YYYYMMDD-slug.md`.
///
/// The date and title slug make concurrent branch additions collision-free
/// without central numbering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecisionId<'a> {
    pub date: &'a str,
    pub slug: &'a str,
}

impl<'a> DecisionId<'a> {
    /// Parse a `DEC-YYYYMMDD-slug` id.
    pub fn parse(id: &'a str) -> Option<Self> {
        Self::parse_key(id.strip_prefix(DECISION_PREFIX)?)
    }

    /// The id a file stem names: `YYYYMMDD-slug`.
    pub fn of_stem(stem: &'a str) -> Option<Self> {
        Self::parse_key(stem)
    }

    /// The id the stem of a decision path or link target names, with or without
    /// `.md`.
    pub fn of_path(path: &'a str) -> Option<Self> {
        Self::of_stem(file_stem(path))
    }

    fn parse_key(key: &'a str) -> Option<Self> {
        let (date, slug) = key.split_once('-')?;
        (is_civil_date(date) && is_dated_slug(slug)).then_some(Self { date, slug })
    }

    /// Whether `stem` is the exact file stem `YYYYMMDD-slug` this id requires.
    pub fn names_file(self, stem: &str) -> bool {
        self.stem() == stem
    }

    /// The file stem `YYYYMMDD-slug` this id requires.
    pub fn stem(self) -> String {
        format!("{}-{}", self.date, self.slug)
    }

    /// The file name `YYYYMMDD-slug.md` this id requires.
    pub fn filename(self) -> String {
        format!("{}-{}.md", self.date, self.slug)
    }
}

impl fmt::Display for DecisionId<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{DECISION_PREFIX}{}-{}", self.date, self.slug)
    }
}

pub fn is_decision_id(value: &str) -> bool {
    DecisionId::parse(value).is_some()
}

/// The dated id of a decision titled `title` on `date` (`YYYYMMDD`), or why
/// there is none.
pub fn dated_decision_id(date: &str, title: &str) -> Result<String, String> {
    if !is_civil_date(date) {
        return Err(format!(
            "date `{date}` is not a calendar date in YYYYMMDD form"
        ));
    }
    let slug = slug(title);
    if slug.is_empty() {
        return Err(format!(
            "title `{title}` has no letters or digits to form a slug"
        ));
    }
    if !is_dated_slug(&slug) {
        return Err(format!(
            "title slug `{slug}` must use only ASCII letters and digits"
        ));
    }
    Ok(DecisionId { date, slug: &slug }.to_string())
}

fn file_stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.strip_suffix(".md").unwrap_or(name)
}

/// Lowercase ASCII words of letters and digits joined by single `-`.
pub fn is_dated_slug(slug: &str) -> bool {
    slug.split('-').all(|word| {
        !word.is_empty()
            && word
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    })
}

/// Whether `date` is eight digits naming a day of the proleptic Gregorian
/// calendar.
pub fn is_civil_date(date: &str) -> bool {
    if date.len() != 8 || !date.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    let field = |range| {
        date.get(range)
            .and_then(|digits: &str| digits.parse::<u32>().ok())
    };
    let (Some(year), Some(month), Some(day)) = (field(0..4), field(4..6), field(6..8)) else {
        return false;
    };
    days_in_month(year, month).is_some_and(|days| (1..=days).contains(&day))
}

const fn is_leap_year(year: u32) -> bool {
    year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
}

/// The number of days in `month` (1 to 12) of `year`.
const fn days_in_month(year: u32, month: u32) -> Option<u32> {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => Some(31),
        4 | 6 | 9 | 11 => Some(30),
        2 if is_leap_year(year) => Some(29),
        2 => Some(28),
        _ => None,
    }
}

/// The `YYYYMMDD` UTC date `days` after 1970-01-01.
pub fn civil_date(mut days: u64) -> String {
    let mut year = 1970;
    loop {
        let length = if is_leap_year(year) { 366 } else { 365 };
        if days < length {
            break;
        }
        days = days.saturating_sub(length);
        year = year.saturating_add(1);
    }
    let mut month = 1;
    while let Some(length) = days_in_month(year, month).map(u64::from)
        && days >= length
    {
        days = days.saturating_sub(length);
        month = month.saturating_add(1);
    }
    format!("{year:04}{month:02}{:02}", days.saturating_add(1))
}

/// The full id of a decision policy pattern: `<decision id>/local-id`.
/// Surrounding whitespace in the local id is not part of the id.
pub fn pattern_id(decision_id: &str, local_id: &str) -> String {
    format!("{decision_id}/{}", local_id.trim())
}

/// Split a full pattern id at its first `/` into its decision id and its
/// non-empty local id.
pub fn split_pattern_id(pattern_id: &str) -> Option<(&str, &str)> {
    let (decision_id, local_id) = pattern_id.split_once('/')?;
    let local_id = local_id.trim();
    (is_decision_id(decision_id) && !local_id.is_empty()).then_some((decision_id, local_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dated_decision_ids_only() {
        assert_eq!(
            DecisionId::parse("DEC-20261117-use-dated-ids"),
            Some(DecisionId {
                date: "20261117",
                slug: "use-dated-ids"
            })
        );
        assert_eq!(
            DecisionId::parse("DEC-20240229-leap-day").map(|id| id.to_string()),
            Some("DEC-20240229-leap-day".to_owned())
        );
        for invalid in [
            "ADR-0042",
            "ADR-20261117-use-dated-ids",
            "DEC-0042",
            "DEC-0042-slug",
            "DEC-20261117",
            "DEC-20261117-",
            "DEC-20261117-Upper",
            "DEC-20261117-double--dash",
            "DEC-20261117-trailing-",
            "DEC-20261301-bad-month",
            "DEC-20261131-bad-day",
            "DEC-20230229-not-leap",
            "DEC-2026111-short-date",
            "DEC-README",
            "20261117-no-prefix",
        ] {
            assert_eq!(DecisionId::parse(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn file_stems_name_their_ids() {
        assert_eq!(DecisionId::of_path("docs/decisions/0007-topic.md"), None);
        assert_eq!(DecisionId::of_path("0007"), None);
        let dated = DecisionId::parse("DEC-20261117-topic").unwrap();
        assert_eq!(
            DecisionId::of_path("docs/decisions/20261117-topic.md"),
            Some(dated)
        );
        assert!(dated.names_file("20261117-topic"));
        assert!(!dated.names_file("20261117-other"));
        assert!(!dated.names_file("20261118-topic"));
        assert_eq!(dated.filename(), "20261117-topic.md");
    }

    #[test]
    fn dated_ids_take_the_title_slug() {
        assert_eq!(
            dated_decision_id("20261117", "Use Dated Decision IDs!").as_deref(),
            Ok("DEC-20261117-use-dated-decision-ids")
        );
        assert!(dated_decision_id("20261117", "!!!").is_err());
        assert!(dated_decision_id("20261117", "Café").is_err());
        assert!(dated_decision_id("20261332", "Topic").is_err());
    }

    #[test]
    fn civil_dates_count_from_the_unix_epoch() {
        assert_eq!(civil_date(0), "19700101");
        assert_eq!(civil_date(59), "19700301");
        assert_eq!(civil_date(11_016), "20000229");
        assert_eq!(civil_date(19_782), "20240229");
        assert_eq!(civil_date(20_774), "20261117");
    }

    #[test]
    fn pattern_ids_split_at_the_first_slash() {
        assert_eq!(
            split_pattern_id("DEC-20261117-foo/local/id"),
            Some(("DEC-20261117-foo", "local/id"))
        );
        assert_eq!(
            split_pattern_id("DEC-20261117-foo/ no-print "),
            Some(("DEC-20261117-foo", "no-print"))
        );
        assert_eq!(split_pattern_id("DEC-20261117-foo/ "), None);
        assert_eq!(split_pattern_id("ADR-0001/no-print"), None);
        assert_eq!(split_pattern_id("guide/local"), None);
    }
}
