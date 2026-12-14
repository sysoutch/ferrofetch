//! A packagizer or filter rule while the rule editor holds it: every field as typed,
//! read back into a rule only when every field makes sense. A regular expression that
//! does not compile, a size that is not a number, a minimum above the maximum, a
//! condition kind with no text or a rule without a name keep the rule from being saved.

use crate::packaging::pattern_compiles;
use crate::view::amounts::{amount_text, fitting_unit, parse_amount, AmountProblem, ByteUnit};
use crate::{
    FilterRule, Language, PackagizerRule, Priority, RuleActions, RuleConditions, TextMatch,
};

/// Separates extensions in the editor's text.
const EXTENSION_SEPARATOR: char = ',';

/// How a text condition compares, or that it is not used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MatchKind {
    #[default]
    Off,
    Contains,
    Wildcard,
    Regex,
}

impl MatchKind {
    pub const ALL: [MatchKind; 4] = [
        MatchKind::Off,
        MatchKind::Contains,
        MatchKind::Wildcard,
        MatchKind::Regex,
    ];
}

/// One text condition as typed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextDraft {
    pub kind: MatchKind,
    pub text: String,
}

/// An optional yes/no action: leave the link's value alone, or set it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tri {
    #[default]
    Unchanged,
    Yes,
    No,
}

impl Tri {
    pub const ALL: [Tri; 3] = [Tri::Unchanged, Tri::Yes, Tri::No];
}

/// Which field of the editor a problem belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DraftField {
    Name,
    FileName,
    Host,
    SourceUrl,
    MinSize,
    MaxSize,
}

/// Why a field keeps the rule from being saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DraftProblem {
    /// A name, or the text of a condition whose kind is chosen, is missing.
    NeedsText,
    /// The regular expression does not compile.
    BadPattern,
    /// The size is not a number.
    NotANumber,
    /// The size uses the thousands separator as a decimal mark ("1.5" in German).
    DecimalSeparator,
    /// The minimum size is larger than the maximum.
    MinAboveMax,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleDraft {
    pub name: String,
    pub enabled: bool,
    pub file_name: TextDraft,
    pub host: TextDraft,
    pub source_url: TextDraft,
    /// Comma-separated, as typed.
    pub extensions: String,
    pub min_size: String,
    pub min_unit: ByteUnit,
    pub max_size: String,
    pub max_unit: ByteUnit,
    /// Empty: leave the folder alone.
    pub save_to: String,
    /// Empty: leave the package alone.
    pub package_name: String,
    pub priority: Option<Priority>,
    pub auto_extract: Tri,
    pub auto_start: Tri,
    pub set_enabled: Tri,
    /// The language sizes are written and read in (decimal mark).
    pub language: Language,
}

impl Default for RuleDraft {
    fn default() -> Self {
        Self::from_parts(
            "",
            true,
            &RuleConditions::default(),
            &RuleActions::default(),
            Language::En,
        )
    }
}

impl RuleDraft {
    /// A new rule: on, matching everything, changing nothing; sizes typed in `language`.
    pub fn new(language: Language) -> Self {
        Self {
            language,
            ..Self::default()
        }
    }

    pub fn of_packagizer(rule: &PackagizerRule, language: Language) -> Self {
        Self::from_parts(&rule.name, rule.enabled, &rule.when, &rule.then, language)
    }

    pub fn of_filter(rule: &FilterRule, language: Language) -> Self {
        Self::from_parts(
            &rule.name,
            rule.enabled,
            &rule.when,
            &RuleActions::default(),
            language,
        )
    }

    fn from_parts(
        name: &str,
        enabled: bool,
        when: &RuleConditions,
        then: &RuleActions,
        language: Language,
    ) -> Self {
        let size = |bound: Option<u64>| match bound {
            Some(bytes) => {
                let unit = fitting_unit(bytes, &ByteUnit::ALL);
                (amount_text(bytes, unit, language), unit)
            }
            // An empty size field offers megabytes, the usual unit for files.
            None => (String::new(), ByteUnit::Mega),
        };
        let (min_size, min_unit) = size(when.min_size);
        let (max_size, max_unit) = size(when.max_size);
        RuleDraft {
            name: name.to_string(),
            enabled,
            file_name: text_draft(&when.file_name),
            host: text_draft(&when.host),
            source_url: text_draft(&when.source_url),
            extensions: when.extensions.join(&format!("{EXTENSION_SEPARATOR} ")),
            min_size,
            min_unit,
            max_size,
            max_unit,
            save_to: then.save_to.clone().unwrap_or_default(),
            package_name: then.package_name.clone().unwrap_or_default(),
            priority: then.priority,
            auto_extract: tri(then.auto_extract),
            auto_start: tri(then.auto_start),
            set_enabled: tri(then.enabled),
            language,
        }
    }

    /// Every field that keeps the rule from being saved, in the editor's order.
    pub fn problems(&self) -> Vec<(DraftField, DraftProblem)> {
        let mut out = Vec::new();
        if self.name.trim().is_empty() {
            out.push((DraftField::Name, DraftProblem::NeedsText));
        }
        for (field, draft) in [
            (DraftField::FileName, &self.file_name),
            (DraftField::Host, &self.host),
            (DraftField::SourceUrl, &self.source_url),
        ] {
            if let Some(problem) = text_problem(draft) {
                out.push((field, problem));
            }
        }
        let min = size_of(&self.min_size, self.min_unit, self.language);
        let max = size_of(&self.max_size, self.max_unit, self.language);
        if let Err(problem) = min {
            out.push((DraftField::MinSize, problem));
        }
        if let Err(problem) = max {
            out.push((DraftField::MaxSize, problem));
        }
        if let (Ok(Some(min)), Ok(Some(max))) = (min, max) {
            if min > max {
                out.push((DraftField::MaxSize, DraftProblem::MinAboveMax));
            }
        }
        out
    }

    /// The conditions, when every field makes sense.
    pub fn conditions(&self) -> Result<RuleConditions, Vec<(DraftField, DraftProblem)>> {
        let problems = self.problems();
        if !problems.is_empty() {
            return Err(problems);
        }
        Ok(RuleConditions {
            file_name: text_match(&self.file_name),
            host: text_match(&self.host),
            source_url: text_match(&self.source_url),
            extensions: self
                .extensions
                .split(EXTENSION_SEPARATOR)
                .map(str::trim)
                .filter(|e| !e.is_empty())
                .map(str::to_string)
                .collect(),
            // Checked just above: both read.
            min_size: size_of(&self.min_size, self.min_unit, self.language).unwrap_or_default(),
            max_size: size_of(&self.max_size, self.max_unit, self.language).unwrap_or_default(),
        })
    }

    /// The actions as set; an empty text and `Unchanged` leave the link's value alone.
    pub fn actions(&self) -> RuleActions {
        let given = |text: &str| {
            let text = text.trim();
            (!text.is_empty()).then(|| text.to_string())
        };
        RuleActions {
            save_to: given(&self.save_to),
            package_name: given(&self.package_name),
            priority: self.priority,
            auto_extract: option_of(self.auto_extract),
            auto_start: option_of(self.auto_start),
            enabled: option_of(self.set_enabled),
        }
    }

    pub fn to_packagizer(&self) -> Result<PackagizerRule, Vec<(DraftField, DraftProblem)>> {
        Ok(PackagizerRule {
            name: self.name.trim().to_string(),
            enabled: self.enabled,
            when: self.conditions()?,
            then: self.actions(),
        })
    }

    pub fn to_filter(&self) -> Result<FilterRule, Vec<(DraftField, DraftProblem)>> {
        Ok(FilterRule {
            name: self.name.trim().to_string(),
            enabled: self.enabled,
            when: self.conditions()?,
        })
    }
}

fn text_draft(m: &Option<TextMatch>) -> TextDraft {
    match m {
        None => TextDraft::default(),
        Some(TextMatch::Contains(text)) => TextDraft {
            kind: MatchKind::Contains,
            text: text.clone(),
        },
        Some(TextMatch::Wildcard(text)) => TextDraft {
            kind: MatchKind::Wildcard,
            text: text.clone(),
        },
        Some(TextMatch::Regex(text)) => TextDraft {
            kind: MatchKind::Regex,
            text: text.clone(),
        },
    }
}

fn tri(value: Option<bool>) -> Tri {
    match value {
        None => Tri::Unchanged,
        Some(true) => Tri::Yes,
        Some(false) => Tri::No,
    }
}

fn option_of(value: Tri) -> Option<bool> {
    match value {
        Tri::Unchanged => None,
        Tri::Yes => Some(true),
        Tri::No => Some(false),
    }
}

/// What keeps a text condition from being used; nothing while it is off.
fn text_problem(draft: &TextDraft) -> Option<DraftProblem> {
    match draft.kind {
        MatchKind::Off => None,
        _ if draft.text.trim().is_empty() => Some(DraftProblem::NeedsText),
        MatchKind::Regex if !pattern_compiles(&draft.text) => Some(DraftProblem::BadPattern),
        _ => None,
    }
}

/// A size bound: `Ok(None)` when the field is empty, `Err` when it is not a number.
fn size_of(text: &str, unit: ByteUnit, language: Language) -> Result<Option<u64>, DraftProblem> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    parse_amount(text, unit, language)
        .map(Some)
        .map_err(|problem| match problem {
            AmountProblem::NotANumber => DraftProblem::NotANumber,
            AmountProblem::DecimalSeparator => DraftProblem::DecimalSeparator,
        })
}

/// `TextMatch` of a typed condition; `None` when the kind is off. A pattern is kept as
/// typed (blanks can belong to it).
fn text_match(draft: &TextDraft) -> Option<TextMatch> {
    let text = draft.text.clone();
    match draft.kind {
        MatchKind::Off => None,
        MatchKind::Contains => Some(TextMatch::Contains(text)),
        MatchKind::Wildcard => Some(TextMatch::Wildcard(text)),
        MatchKind::Regex => Some(TextMatch::Regex(text)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full_rule() -> PackagizerRule {
        PackagizerRule {
            name: "Linux images".into(),
            enabled: true,
            when: RuleConditions {
                file_name: Some(TextMatch::Wildcard("*.iso".into())),
                host: Some(TextMatch::Contains("example".into())),
                source_url: Some(TextMatch::Regex("^https://".into())),
                extensions: vec!["iso".into(), "img".into()],
                min_size: Some(1536),
                max_size: Some(4 * 1024 * 1024 * 1024),
            },
            then: RuleActions {
                save_to: Some("D:\\iso\\<host>".into()),
                package_name: Some("<package> (<date:YYYY-MM-DD>)".into()),
                priority: Some(Priority::Higher),
                auto_extract: Some(false),
                auto_start: Some(true),
                enabled: None,
            },
        }
    }

    #[test]
    fn a_rule_reads_back_unchanged() {
        let rule = full_rule();
        let draft = RuleDraft::of_packagizer(&rule, Language::De);
        assert_eq!(draft.extensions, "iso, img");
        assert_eq!(
            (draft.min_size.as_str(), draft.min_unit),
            ("1,5", ByteUnit::Kilo)
        );
        assert_eq!(
            (draft.max_size.as_str(), draft.max_unit),
            ("4", ByteUnit::Giga)
        );
        assert_eq!(draft.set_enabled, Tri::Unchanged);
        assert_eq!(draft.problems(), []);
        assert_eq!(draft.to_packagizer(), Ok(rule.clone()));

        let filter = FilterRule {
            name: rule.name.clone(),
            enabled: false,
            when: rule.when.clone(),
        };
        assert_eq!(
            RuleDraft::of_filter(&filter, Language::En).to_filter(),
            Ok(filter)
        );
    }

    #[test]
    fn a_new_rule_matches_everything_and_changes_nothing_but_needs_a_name() {
        let mut draft = RuleDraft::new(Language::En);
        assert!(draft.enabled);
        assert_eq!(
            draft.problems(),
            [(DraftField::Name, DraftProblem::NeedsText)]
        );
        draft.name = "  All  ".into();
        let rule = draft.to_packagizer().unwrap();
        assert_eq!(rule.name, "All", "trimmed");
        assert_eq!(rule.when, RuleConditions::default());
        assert_eq!(rule.then, RuleActions::default());
    }

    #[test]
    fn a_pattern_that_does_not_compile_keeps_the_rule_from_being_saved() {
        let mut draft = RuleDraft::new(Language::En);
        draft.name = "x".into();
        draft.host = TextDraft {
            kind: MatchKind::Regex,
            text: "(unclosed".into(),
        };
        assert_eq!(
            draft.problems(),
            [(DraftField::Host, DraftProblem::BadPattern)]
        );
        assert!(draft.to_packagizer().is_err());
        assert!(draft.to_filter().is_err());
        // The same text is fine as a plain "contains".
        draft.host.kind = MatchKind::Contains;
        assert!(draft.to_filter().is_ok());
    }

    #[test]
    fn every_field_problem_is_named() {
        let mut draft = RuleDraft::new(Language::En);
        draft.file_name = TextDraft {
            kind: MatchKind::Wildcard,
            text: "  ".into(),
        };
        draft.source_url = TextDraft {
            kind: MatchKind::Off,
            text: "(ignored while off".into(),
        };
        draft.min_size = "lots".into();
        draft.max_size = "-2".into();
        assert_eq!(
            draft.problems(),
            [
                (DraftField::Name, DraftProblem::NeedsText),
                (DraftField::FileName, DraftProblem::NeedsText),
                (DraftField::MinSize, DraftProblem::NotANumber),
                (DraftField::MaxSize, DraftProblem::NotANumber),
            ]
        );
        draft.name = "n".into();
        draft.file_name.text = "*.zip".into();
        draft.min_size = "2".into();
        draft.min_unit = ByteUnit::Mega;
        draft.max_size = "1".into();
        draft.max_unit = ByteUnit::Mega;
        assert_eq!(
            draft.problems(),
            [(DraftField::MaxSize, DraftProblem::MinAboveMax)]
        );
    }

    #[test]
    fn sizes_are_read_with_the_language_decimal_mark() {
        let mut draft = RuleDraft::new(Language::De);
        draft.name = "n".into();
        draft.min_size = "1.5".into();
        draft.max_size = "1.000".into();
        assert_eq!(
            draft.problems(),
            [(DraftField::MinSize, DraftProblem::DecimalSeparator)]
        );
        draft.min_size = "1,5".into();
        draft.min_unit = ByteUnit::Kilo;
        draft.max_unit = ByteUnit::Kilo;
        let when = draft.conditions().unwrap();
        assert_eq!(
            (when.min_size, when.max_size),
            (Some(1536), Some(1000 * 1024))
        );
    }

    #[test]
    fn extensions_are_read_from_a_comma_separated_list() {
        let mut draft = RuleDraft::new(Language::En);
        draft.name = "n".into();
        draft.extensions = " zip, .RAR ,, 7z ".into();
        let when = draft.conditions().unwrap();
        assert_eq!(when.extensions, ["zip", ".RAR", "7z"]);
    }

    #[test]
    fn actions_left_empty_change_nothing() {
        let mut draft = RuleDraft::new(Language::En);
        draft.save_to = "   ".into();
        draft.package_name = String::new();
        draft.auto_extract = Tri::No;
        draft.set_enabled = Tri::Yes;
        let then = draft.actions();
        assert_eq!(then.save_to, None);
        assert_eq!(then.package_name, None);
        assert_eq!(then.auto_extract, Some(false));
        assert_eq!(then.enabled, Some(true));
        assert_eq!(then.auto_start, None);
    }
}
