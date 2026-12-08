//! Diagnostic identity, repairs, and the exact source locations shared by
//! diagnostic producers and output adapters.

use std::ops::Range;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::markdown::line_index;

#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash)]
pub enum DiagnosticCode {
    AmbiguousPolicyPatternBody,
    AmbiguousSourceLink,
    BrokenLink,
    CheckFailed,
    DecisionDirNonDecision,
    DecisionFilename,
    DecisionImmutabilityViolation,
    DecisionLocation,
    DocumentFormat,
    DuplicateId,
    DuplicatePatternId,
    DuplicatePolicyPattern,
    EmptyPolicyPattern,
    EmptyTargetScope,
    EnforcementFailed,
    ImportPolicyViolation,
    InconsistentSupersession,
    InvalidDecisionId,
    InvalidFrontmatter,
    InvalidGlob,
    InvalidKind,
    InvalidPolicyPattern,
    LegacySourceTarget,
    MissingId,
    MissingPolicyGoverns,
    MissingPolicyPatternBody,
    MissingPolicyPatternDefinition,
    MissingPolicyPatternId,
    MissingPolicyPatternLanguage,
    NonPortableNoteLink,
    NotAVault,
    PolicyViolation,
    SourceWikilink,
    SupersessionCycle,
    UnknownSupersededBy,
    UnknownSupersedes,
    UnresolvedGoverns,
    UnresolvedPattern,
    UnresolvedTarget,
    VaultOutsideGitRoot,
}

impl DiagnosticCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AmbiguousPolicyPatternBody => "ambiguous-policy-pattern-body",
            Self::AmbiguousSourceLink => "ambiguous-source-link",
            Self::BrokenLink => "broken-link",
            Self::CheckFailed => "check-failed",
            Self::DecisionDirNonDecision => "decision-dir-non-decision",
            Self::DecisionFilename => "decision-filename",
            Self::DecisionImmutabilityViolation => "decision-immutability-violation",
            Self::DecisionLocation => "decision-location",
            Self::DocumentFormat => "document-format",
            Self::DuplicateId => "duplicate-id",
            Self::DuplicatePatternId => "duplicate-pattern-id",
            Self::DuplicatePolicyPattern => "duplicate-policy-pattern",
            Self::EmptyPolicyPattern => "empty-policy-pattern",
            Self::EmptyTargetScope => "empty-target-scope",
            Self::EnforcementFailed => "enforcement-failed",
            Self::ImportPolicyViolation => "import-policy-violation",
            Self::InconsistentSupersession => "inconsistent-supersession",
            Self::InvalidDecisionId => "invalid-decision-id",
            Self::InvalidFrontmatter => "invalid-frontmatter",
            Self::InvalidGlob => "invalid-glob",
            Self::InvalidKind => "invalid-kind",
            Self::InvalidPolicyPattern => "invalid-policy-pattern",
            Self::LegacySourceTarget => "legacy-source-target",
            Self::MissingId => "missing-id",
            Self::MissingPolicyGoverns => "missing-policy-governs",
            Self::MissingPolicyPatternBody => "missing-policy-pattern-body",
            Self::MissingPolicyPatternDefinition => "missing-policy-pattern-definition",
            Self::MissingPolicyPatternId => "missing-policy-pattern-id",
            Self::MissingPolicyPatternLanguage => "missing-policy-pattern-language",
            Self::NonPortableNoteLink => "non-portable-note-link",
            Self::NotAVault => "not-a-vault",
            Self::PolicyViolation => "policy-violation",
            Self::SourceWikilink => "source-wikilink",
            Self::SupersessionCycle => "supersession-cycle",
            Self::UnknownSupersededBy => "unknown-superseded-by",
            Self::UnknownSupersedes => "unknown-supersedes",
            Self::UnresolvedGoverns => "unresolved-governs",
            Self::UnresolvedPattern => "unresolved-pattern",
            Self::UnresolvedTarget => "unresolved-target",
            Self::VaultOutsideGitRoot => "vault-outside-git-root",
        }
    }

    pub const fn fix(self) -> &'static str {
        match self {
            Self::AmbiguousPolicyPatternBody => {
                "Give the pattern either `pattern` or `rule`, and not both."
            }
            Self::AmbiguousSourceLink => {
                "Name the file in the link, as in `[[src/lib.rs#fn:run]]`, so one source resolves."
            }
            Self::BrokenLink => "Correct the link target, or add the note it names.",
            Self::CheckFailed => "Repair the diagnostics above, then run `criv check`.",
            Self::DecisionDirNonDecision => {
                "Set `kind: decision` in the frontmatter, or move the file out of the decision directory."
            }
            Self::DecisionFilename => {
                "Rename the file to its id without `DEC-`, as in `YYYYMMDD-kebab-title.md`."
            }
            Self::DecisionImmutabilityViolation => {
                "Restore the accepted decision, and record the change in a new decision with `supersedes:`."
            }
            Self::DecisionLocation => "Move the decision into the decision directory.",
            Self::DocumentFormat => {
                "Use required frontmatter and one H1 matching title; active decisions require Context, Decision, and Consequences H2 sections."
            }
            Self::DuplicatePatternId => "Give each pattern a unique `id`.",
            Self::DuplicateId => "Give the note an `id` no other note uses.",
            Self::DuplicatePolicyPattern => {
                "Give each policy pattern in the decision a unique `id`."
            }
            Self::EmptyPolicyPattern => "Give the policy pattern a non-empty `id`.",
            Self::EmptyTargetScope => {
                "Correct the target scope glob so it matches a source file, or remove it."
            }
            Self::EnforcementFailed => "Run `criv check` for the diagnostics, then repair them.",
            Self::ImportPolicyViolation => {
                "Remove the import, or widen the import policy in criv.toml."
            }
            Self::InconsistentSupersession => {
                "Make `supersedes` and `superseded_by` agree in both decisions."
            }
            Self::InvalidDecisionId => {
                "Use the id and file name that `criv decision new <title>` creates for the title."
            }
            Self::InvalidFrontmatter => "Correct the YAML frontmatter block.",
            Self::InvalidGlob => "Correct the glob syntax, as in `src/**/*.rs`.",
            Self::InvalidKind => "Set `kind` to `doc` or to `decision`.",
            Self::InvalidPolicyPattern => "Correct the ast-grep pattern or rule syntax.",
            Self::LegacySourceTarget | Self::SourceWikilink => {
                "Rewrite the target as an AST-aware selector, as in `src/main.rs#fn:run`."
            }
            Self::MissingId => "Add an `id` to the note frontmatter.",
            Self::MissingPolicyGoverns => {
                "Add a non-empty `governs:` scope to the decision (use `governs: [\"**\"]` for repository-wide policies)."
            }
            Self::MissingPolicyPatternBody => "Give the pattern a `pattern` or a `rule`.",
            Self::MissingPolicyPatternDefinition => {
                "Give the policy pattern a `language` and a `pattern` or a `rule`."
            }
            Self::MissingPolicyPatternId => "Give the policy pattern an `id`.",
            Self::MissingPolicyPatternLanguage => "Set `language` on the policy pattern.",
            Self::NonPortableNoteLink => "Use the portable link form `[[note-id|Text]]`.",
            Self::NotAVault => "criv init",
            Self::PolicyViolation => {
                "Change the code, or write a successor decision that retires the policy."
            }
            Self::SupersessionCycle => {
                "Break the cycle: a decision cannot supersede its own ancestor."
            }
            Self::UnknownSupersededBy | Self::UnknownSupersedes => {
                "Name a decision that exists, or add the missing decision."
            }
            Self::UnresolvedGoverns => {
                "Run `criv decision reconcile-sources --base <ref>` for a rename, or add a successor decision for a deletion."
            }
            Self::UnresolvedPattern => "Correct the pattern reference, or declare the pattern.",
            Self::UnresolvedTarget => {
                "Correct the target, or run `criv watch --once` to refresh the state."
            }
            Self::VaultOutsideGitRoot => {
                "Run criv from the worktree root, or make the vault its own repository."
            }
        }
    }
}

impl std::fmt::Display for DiagnosticCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl Serialize for DiagnosticCode {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl Ord for DiagnosticCode {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.as_str().cmp(other.as_str())
    }
}

impl PartialOrd for DiagnosticCode {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

impl Severity {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
        }
    }
}

/// One finding about a repository path, in the order `sort` gives it.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct Diagnostic {
    severity: Severity,
    code: DiagnosticCode,
    path: String,
    line: Option<usize>,
    message: String,
    location: Option<SourceLocation>,
}

impl Diagnostic {
    pub(crate) fn error(
        code: DiagnosticCode,
        path: &str,
        line: Option<usize>,
        message: impl Into<String>,
    ) -> Self {
        Self::new(Severity::Error, code, path, line, message)
    }

    pub(crate) fn warning(
        code: DiagnosticCode,
        path: &str,
        line: Option<usize>,
        message: impl Into<String>,
    ) -> Self {
        Self::new(Severity::Warning, code, path, line, message)
    }

    fn new(
        severity: Severity,
        code: DiagnosticCode,
        path: &str,
        line: Option<usize>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            severity,
            code,
            path: path.into(),
            line,
            message: message.into(),
            location: None,
        }
    }

    /// An exact location replaces the line with the location's first line.
    #[must_use]
    pub(crate) fn at(mut self, location: Option<SourceLocation>) -> Self {
        if let Some(line) = location.as_ref().and_then(SourceLocation::line) {
            self.line = Some(line);
        }
        self.location = location;
        self
    }

    pub(crate) const fn severity(&self) -> Severity {
        self.severity
    }

    pub(crate) const fn code(&self) -> DiagnosticCode {
        self.code
    }

    pub(crate) fn path(&self) -> &str {
        &self.path
    }

    pub(crate) const fn line(&self) -> Option<usize> {
        self.line
    }

    pub(crate) fn message(&self) -> &str {
        &self.message
    }

    pub(crate) const fn location(&self) -> Option<&SourceLocation> {
        self.location.as_ref()
    }

    pub(crate) const fn is_error(&self) -> bool {
        matches!(self.severity, Severity::Error)
    }

    pub(crate) const fn is_warning(&self) -> bool {
        matches!(self.severity, Severity::Warning)
    }

    pub(crate) fn describe(&self) -> String {
        self.line.map_or_else(
            || format!("{}: {}", self.path, self.message),
            |line| format!("{}:{line}: {}", self.path, self.message),
        )
    }
}

/// Order diagnostics by path, then line (a missing line first), then code.
pub fn sort(diagnostics: &mut [Diagnostic]) {
    diagnostics.sort_by(|a, b| {
        (&a.path, a.line.unwrap_or(0), a.code).cmp(&(&b.path, b.line.unwrap_or(0), b.code))
    });
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct ByteSpan {
    start: usize,
    end: usize,
}

impl ByteSpan {
    fn new(source: &str, range: Range<usize>) -> Option<Self> {
        (range.start <= range.end
            && range.end <= source.len()
            && source.is_char_boundary(range.start)
            && source.is_char_boundary(range.end))
        .then_some(Self {
            start: range.start,
            end: range.end,
        })
    }
}

#[derive(Debug, Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
pub struct LspPosition {
    pub(crate) line: usize,
    pub(crate) character: usize,
}

#[derive(Debug, Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
pub struct LspRange {
    pub(crate) start: LspPosition,
    pub(crate) end: LspPosition,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct GithubLocation {
    pub(crate) line: usize,
    pub(crate) column: Option<usize>,
    pub(crate) end_line: usize,
    pub(crate) end_column: Option<usize>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct SourceLocation {
    source: Arc<str>,
    span: ByteSpan,
}

impl SourceLocation {
    pub(crate) fn new(source: Arc<str>, range: Range<usize>) -> Option<Self> {
        let span = ByteSpan::new(&source, range)?;
        Some(Self { source, span })
    }

    fn line(&self) -> Option<usize> {
        self.lsp_range()?.start.line.checked_add(1)
    }

    pub(crate) fn lsp_range(&self) -> Option<LspRange> {
        Some(LspRange {
            start: byte_to_lsp_position(&self.source, self.span.start)?,
            end: byte_to_lsp_position(&self.source, self.span.end)?,
        })
    }

    pub(crate) fn github_location(&self) -> Option<GithubLocation> {
        let start = byte_to_character_position(&self.source, self.span.start)?;
        let end = if self.span.start == self.span.end {
            start
        } else {
            inclusive_end_position(&self.source, self.span.end)?
        };
        let same_line = start.line == end.line;
        Some(GithubLocation {
            line: start.line.checked_add(1)?,
            column: same_line.then(|| start.character.checked_add(1)).flatten(),
            end_line: end.line.checked_add(1)?,
            end_column: same_line.then(|| end.character.checked_add(1)).flatten(),
        })
    }
}

fn inclusive_end_position(source: &str, end: usize) -> Option<LspPosition> {
    let (offset, character) = source.get(..end)?.char_indices().next_back()?;
    let (line, prefix) = line_prefix(source, offset)?;
    if character == '\n'
        || character == '\r' && source.as_bytes().get(offset.checked_add(1)?) == Some(&b'\n')
    {
        return Some(LspPosition {
            line,
            character: prefix.chars().count().saturating_sub(1),
        });
    }
    Some(LspPosition {
        line,
        character: prefix.chars().count(),
    })
}

fn byte_to_lsp_position(source: &str, offset: usize) -> Option<LspPosition> {
    let (line, prefix) = line_prefix(source, offset)?;
    Some(LspPosition {
        line,
        character: prefix.chars().map(char::len_utf16).sum(),
    })
}

fn byte_to_character_position(source: &str, offset: usize) -> Option<LspPosition> {
    let (line, prefix) = line_prefix(source, offset)?;
    Some(LspPosition {
        line,
        character: prefix.chars().count(),
    })
}

/// The zero-based line of `offset` and the text of that line before it; a
/// CR that ends the line with the LF at `offset` is not part of the text.
fn line_prefix(source: &str, offset: usize) -> Option<(usize, &str)> {
    if offset > source.len() || !source.is_char_boundary(offset) {
        return None;
    }
    let before = source.get(..offset)?;
    let line_start = before
        .rfind('\n')
        .map_or(Some(0), |newline| newline.checked_add(1))?;
    let mut prefix = source.get(line_start..offset)?;
    if prefix.ends_with('\r') && source.as_bytes().get(offset) == Some(&b'\n') {
        prefix = prefix.strip_suffix('\r')?;
    }
    Some((line_index(source, offset), prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_utf8_boundaries_and_order() {
        let source = "a😀b";
        assert!(ByteSpan::new(source, 1..5).is_some());
        assert!(ByteSpan::new(source, 2..5).is_none());
        assert!(ByteSpan::new(source, Range { start: 5, end: 4 }).is_none());
        assert!(ByteSpan::new(source, 0..20).is_none());
    }

    #[test]
    fn converts_unicode_crlf_multiline_and_empty_ranges() {
        let source: Arc<str> = Arc::from("a😀b\r\nçd\n");
        let same_line = SourceLocation::new(source.clone(), 1..6).unwrap();
        assert_eq!(
            same_line.lsp_range(),
            Some(LspRange {
                start: LspPosition {
                    line: 0,
                    character: 1,
                },
                end: LspPosition {
                    line: 0,
                    character: 4,
                },
            })
        );
        assert_eq!(
            same_line.github_location(),
            Some(GithubLocation {
                line: 1,
                column: Some(2),
                end_line: 1,
                end_column: Some(3),
            })
        );

        let multiline = SourceLocation::new(source.clone(), 5..11).unwrap();
        assert_eq!(
            multiline.lsp_range(),
            Some(LspRange {
                start: LspPosition {
                    line: 0,
                    character: 3,
                },
                end: LspPosition {
                    line: 1,
                    character: 2,
                },
            })
        );
        assert_eq!(
            multiline.github_location(),
            Some(GithubLocation {
                line: 1,
                column: None,
                end_line: 2,
                end_column: None,
            })
        );

        let empty = SourceLocation::new(source, 8..8).unwrap();
        let range = empty.lsp_range().unwrap();
        assert_eq!(range.start, range.end);
        assert_eq!(
            empty.github_location(),
            Some(GithubLocation {
                line: 2,
                column: Some(1),
                end_line: 2,
                end_column: Some(1),
            })
        );
    }
}
