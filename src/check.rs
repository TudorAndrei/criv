mod document;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::Serialize;
use usage_rs::{Args as UsageArgs, ValueEnum};

use crate::config::{CONFIG_FILE, Config};
use crate::diagnostic::{self, Diagnostic, DiagnosticCode, LspRange, Severity, SourceLocation};
use crate::git::{ChangeStatus, ChangedSet};
use crate::identity::{DecisionId, slug};
use crate::markdown::LinkTarget;
use crate::policy_scan::PolicyScanPlan;
use crate::repository::RepositoryFiles;
use crate::vault::{LoadOptions, Note, NoteKind, ResolvedLink, SourceTargetResolution, Vault};
use crate::{CrivError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Format {
    Text,
    Json,
    Github,
}

/// Validate the decisions, their source references, and their policies.
///
/// Every diagnostic prints the `fix:` that repairs it, and a failed run ends
/// with one `next:` command. The check is read-only.
#[derive(Debug, UsageArgs)]
pub struct CheckOptions {
    /// Print text, one JSON object per diagnostic, or GitHub annotations.
    #[usage(long, value_enum, default = "text")]
    format: Format,
    /// Keep only diagnostics that contain this text; the exit status follows.
    #[usage(long)]
    filter: Option<String>,
    /// Validate safely scoped facts for the staged Git transaction.
    ///
    /// Renames, deletions, decision edits, and configuration edits run the full
    /// check. A passing changed check is a pre-commit fast path; plain
    /// `criv check` stays the authority for CI.
    #[usage(long)]
    changed: bool,
}

#[derive(Serialize)]
struct JsonDiagnostic<'a> {
    severity: Severity,
    code: DiagnosticCode,
    path: &'a str,
    line: Option<usize>,
    message: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    range: Option<LspRange>,
    fix: &'static str,
}

impl<'a> JsonDiagnostic<'a> {
    fn new(diagnostic: &'a Diagnostic) -> Self {
        Self {
            severity: diagnostic.severity(),
            code: diagnostic.code(),
            path: diagnostic.path(),
            line: diagnostic.line(),
            message: diagnostic.message(),
            range: diagnostic.location().and_then(SourceLocation::lsp_range),
            fix: diagnostic.code().fix(),
        }
    }
}

pub fn run(root: &Path, options: &CheckOptions) -> Result<()> {
    let files = crate::config::open_vault(root)?;
    let mut diagnostics = if options.changed {
        validate_changed(&files)?
    } else {
        validate_all_from(&files)?
    };

    if let Some(filter) = &options.filter {
        diagnostics.retain(|diag| {
            diag.path().contains(filter)
                || diag.message().contains(filter)
                || diag.code().as_str().contains(filter)
        });
    }

    match options.format {
        Format::Text => {
            print_text(&diagnostics);
            if !options.changed
                && let Some(advisory) = crate::install::outdated_skills_advisory(&files)
            {
                println!("{advisory}");
            }
        }
        Format::Json => print_json(&diagnostics)?,
        Format::Github => print_github(&diagnostics),
    }

    if diagnostics.iter().any(Diagnostic::is_error) {
        if options.format == Format::Text {
            println!("next: {}", next_command(&diagnostics));
        }
        return Err(CrivError::coded(
            DiagnosticCode::CheckFailed,
            "check failed",
        ));
    }

    Ok(())
}

pub fn validate_all_from(files: &RepositoryFiles) -> Result<Vec<Diagnostic>> {
    validate_all(&Vault::load(files, LoadOptions::default())?)
}

fn validate_all(vault: &Vault) -> Result<Vec<Diagnostic>> {
    let Validation {
        mut diagnostics,
        policies,
    } = validate_vault(vault);
    diagnostics.extend(policies.scan(vault, None)?);
    diagnostic::sort(&mut diagnostics);
    Ok(diagnostics)
}

fn validate_changed(files: &RepositoryFiles) -> Result<Vec<Diagnostic>> {
    let changes = crate::git::GitRepository::open(files.root())?
        .changed_set(&crate::git::Comparison::Staged, &[])?;
    if changes.entries.is_empty() {
        return Ok(Vec::new());
    }

    let vault = Vault::load(files, LoadOptions::default())?;
    let Some(changed_paths) = changed_scope(&changes, vault.config()) else {
        return validate_all(&vault);
    };
    let Validation {
        mut diagnostics,
        policies,
    } = validate_changed_vault(&vault, &changed_paths);
    diagnostics.extend(policies.scan(&vault, Some(&changed_paths))?);
    diagnostic::sort(&mut diagnostics);
    Ok(diagnostics)
}

/// The paths a check of `changes` may be limited to, or `None` when the
/// change can alter what a full check finds beyond its own paths: a deletion
/// or rename, a decision, or the configuration.
pub fn changed_scope(changes: &ChangedSet, config: &Config) -> Option<BTreeSet<String>> {
    (!changed_scope_requires_full_check(changes, &config.decisions_prefix()))
        .then(|| changes.affected_paths())
}

fn changed_scope_requires_full_check(changes: &ChangedSet, decisions_prefix: &str) -> bool {
    changes.entries.iter().any(|entry| {
        matches!(
            entry.status,
            ChangeStatus::Deleted | ChangeStatus::Renamed | ChangeStatus::Other
        ) || [
            &entry.path,
            entry.previous_path.as_ref().unwrap_or(&entry.path),
        ]
        .into_iter()
        .any(|path| path == CONFIG_FILE || path.starts_with(decisions_prefix))
    })
}

/// The vault diagnostics and the policy plan they were checked with, which
/// the caller reuses to scan for violations or to publish State.
pub struct Validation {
    pub(crate) diagnostics: Vec<Diagnostic>,
    pub(crate) policies: PolicyScanPlan,
}

pub fn validate_vault(vault: &Vault) -> Validation {
    let policies = PolicyScanPlan::new(vault);
    let mut diagnostics = Vec::new();
    validate_notes(vault, &mut diagnostics);
    diagnostics.extend_from_slice(policies.definition_diagnostics());
    validate_links(vault, &mut diagnostics);
    validate_supersession(vault, &mut diagnostics);
    diagnostic::sort(&mut diagnostics);
    Validation {
        diagnostics,
        policies,
    }
}

fn validate_changed_vault(vault: &Vault, changed_paths: &BTreeSet<String>) -> Validation {
    let policies = PolicyScanPlan::new(vault);
    let mut diagnostics = Vec::new();
    for note in vault
        .notes()
        .iter()
        .filter(|note| changed_paths.contains(note.rel_path()))
    {
        validate_note_local(vault, note, &mut diagnostics);
        validate_note_links(vault, note, &mut diagnostics);
    }
    diagnostics.extend(
        policies
            .definition_diagnostics()
            .iter()
            .filter(|diagnostic| changed_paths.contains(diagnostic.path()))
            .cloned(),
    );
    diagnostic::sort(&mut diagnostics);
    Validation {
        diagnostics,
        policies,
    }
}

fn validate_notes(vault: &Vault, diagnostics: &mut Vec<Diagnostic>) {
    let mut ids: BTreeMap<&str, Vec<&Note>> = BTreeMap::new();
    for note in vault.notes() {
        validate_note_local(vault, note, diagnostics);
        if let Some(id) = note.id() {
            ids.entry(id).or_default().push(note);
        }
    }

    for (id, notes) in ids {
        if notes.len() > 1 {
            for note in notes {
                diagnostics.push(Diagnostic::error(
                    DiagnosticCode::DuplicateId,
                    note.rel_path(),
                    None,
                    format!("duplicate note id `{id}`"),
                ));
            }
        }
    }
}

fn validate_note_local(vault: &Vault, note: &Note, diagnostics: &mut Vec<Diagnostic>) {
    if let Some(err) = note.frontmatter_error() {
        diagnostics.push(
            Diagnostic::error(
                DiagnosticCode::InvalidFrontmatter,
                note.rel_path(),
                None,
                err,
            )
            .at(note.frontmatter_error_location().cloned()),
        );
        return;
    }

    if note.id().is_none_or(|id| id.trim().is_empty()) {
        diagnostics.push(Diagnostic::error(
            DiagnosticCode::MissingId,
            note.rel_path(),
            None,
            "note is missing required frontmatter `id`",
        ));
    }

    match note.kind() {
        NoteKind::Doc | NoteKind::Decision => {}
        NoteKind::Unknown => diagnostics.push(Diagnostic::error(
            DiagnosticCode::InvalidKind,
            note.rel_path(),
            None,
            "note frontmatter `kind` must be `doc` or `decision`",
        )),
    }

    if note.kind() == NoteKind::Decision {
        validate_decision_note(vault, note, diagnostics);
    } else if vault.config().is_decision_path(note.rel_path()) {
        diagnostics.push(Diagnostic::error(
            DiagnosticCode::DecisionDirNonDecision,
            note.rel_path(),
            None,
            "decision directory may contain only `kind: decision` notes plus README.md",
        ));
    }

    document::validate(note, vault.is_historical_decision(note), diagnostics);
    validate_targets(vault, note, diagnostics);
}

fn validate_decision_note(vault: &Vault, note: &Note, diagnostics: &mut Vec<Diagnostic>) {
    let decision_id = note.id().and_then(DecisionId::parse);
    let title_slug = note.title().map(slug);
    match decision_id {
        None => diagnostics.push(Diagnostic::error(
            DiagnosticCode::InvalidDecisionId,
            note.rel_path(),
            None,
            "decision id must match DEC-YYYYMMDD-kebab-case-title",
        )),
        Some(DecisionId { date, slug }) => {
            if let Some(title_slug) = title_slug.as_deref().filter(|title| *title != slug) {
                diagnostics.push(Diagnostic::error(
                    DiagnosticCode::InvalidDecisionId,
                    note.rel_path(),
                    None,
                    format!(
                        "decision id must end with the title slug, as in `DEC-{date}-{title_slug}`"
                    ),
                ));
            }
        }
    }

    let config = vault.config();
    if !note.rel_path().starts_with(&config.decisions_prefix()) {
        diagnostics.push(Diagnostic::error(
            DiagnosticCode::DecisionLocation,
            note.rel_path(),
            None,
            format!(
                "decision notes must live under {}/{}",
                config.docs_dir(),
                config.decisions_dir()
            ),
        ));
    }

    let title_slug = title_slug.unwrap_or_default();
    if let Some(decision_id) = decision_id
        && !title_slug.is_empty()
        && !note
            .path()
            .file_stem()
            .and_then(|stem| stem.to_str())
            .is_some_and(|stem| decision_id.names_file(stem))
    {
        diagnostics.push(Diagnostic::error(
            DiagnosticCode::DecisionFilename,
            note.rel_path(),
            None,
            format!(
                "decision filename must be the id without `DEC-`: YYYYMMDD-kebab-case-title.md, as in `{}`",
                decision_id.filename()
            ),
        ));
    }
}

fn validate_targets(vault: &Vault, note: &Note, diagnostics: &mut Vec<Diagnostic>) {
    if !vault.is_historical_decision(note) {
        for target in note.targets_symbols() {
            let link = LinkTarget::parse(target);
            match vault.resolve_source_target(link) {
                SourceTargetResolution::Resolved { path, .. } => {
                    if let Some(canonical) = vault.canonical_source_target(link, &path)
                        && (link.is_source() || link.source_body() != canonical)
                    {
                        diagnostics.push(Diagnostic::warning(
                            DiagnosticCode::LegacySourceTarget,
                            note.rel_path(),
                            None,
                            format!(
                                "target symbol `{target}` is a legacy source target; use AST-aware source selector `{canonical}`"
                            ),
                        ));
                    }
                }
                SourceTargetResolution::MissingFile => {
                    diagnostics.push(Diagnostic::error(
                        DiagnosticCode::UnresolvedTarget,
                        note.rel_path(),
                        None,
                        format!("target symbol `{target}` does not resolve to a source file"),
                    ));
                }
                SourceTargetResolution::MissingFragment { path } => {
                    diagnostics.push(Diagnostic::error(
                        DiagnosticCode::UnresolvedTarget,
                        note.rel_path(),
                        None,
                        format!(
                            "target symbol `{target}` resolves to `{path}` but does not resolve to a source symbol"
                        ),
                    ));
                }
            }
        }
    }

    for pattern in note.target_pattern_refs() {
        if vault.resolve_policy_pattern(&pattern.id).is_none() {
            diagnostics.push(Diagnostic::error(
                DiagnosticCode::UnresolvedPattern,
                note.rel_path(),
                Some(pattern.line),
                format!("pattern reference `{}` does not resolve", pattern.id),
            ));
        }
    }

    if !vault.is_historical_decision(note) {
        for (scope, selection) in note
            .targets_scope()
            .iter()
            .zip(vault.source_files_per_glob(note.targets_scope()))
        {
            match selection {
                Ok(files) if files.is_empty() => diagnostics.push(Diagnostic::warning(
                    DiagnosticCode::EmptyTargetScope,
                    note.rel_path(),
                    None,
                    format!("target scope `{scope}` matches no source files"),
                )),
                Ok(_) => {}
                Err(error) => diagnostics.push(invalid_glob(note, "target scope", scope, &error)),
            }
        }

        diagnostics.extend(unresolved_governs(vault, note));
    }
}

fn unresolved_governs(vault: &Vault, note: &Note) -> Vec<Diagnostic> {
    let governs = note.governs();
    if governs.is_empty() {
        if note.kind() == NoteKind::Decision && !note.policy_patterns().is_empty() {
            return vec![Diagnostic::error(
                DiagnosticCode::MissingPolicyGoverns,
                note.rel_path(),
                None,
                "decision declares `policy.patterns` without a `governs:` scope",
            )];
        }
        return Vec::new();
    }
    governs
        .iter()
        .zip(vault.source_files_per_glob(governs))
        .filter_map(|(governs, selection)| match selection {
            Ok(files) if files.is_empty() => Some(Diagnostic::error(
                DiagnosticCode::UnresolvedGoverns,
                note.rel_path(),
                None,
                format!("governs glob `{governs}` matches no source files"),
            )),
            Ok(_) => None,
            Err(error) => Some(invalid_glob(note, "governs glob", governs, &error)),
        })
        .collect()
}

fn invalid_glob(note: &Note, label: &str, glob: &str, error: &str) -> Diagnostic {
    Diagnostic::error(
        DiagnosticCode::InvalidGlob,
        note.rel_path(),
        None,
        format!("{label} `{glob}` is not a valid glob: {error}"),
    )
}

/// The State publication gate. Unresolved effective governance blocks
/// publication before any policy work; otherwise the full validation, whose
/// policy plan State publishes.
pub fn validate_for_publication(vault: &Vault) -> Result<Validation> {
    let blockers = publication_blocking_diagnostics(vault);
    if !blockers.is_empty() {
        return Err(CrivError::new(format!(
            "state publication blocked by unresolved effective decision governance:\n{}",
            blockers
                .iter()
                .map(Diagnostic::describe)
                .collect::<Vec<_>>()
                .join("\n")
        )));
    }
    Ok(validate_vault(vault))
}

fn publication_blocking_diagnostics(vault: &Vault) -> Vec<Diagnostic> {
    let mut diagnostics = vault
        .notes()
        .iter()
        .filter(|note| vault.is_effective_decision(note))
        .flat_map(|note| unresolved_governs(vault, note))
        .collect::<Vec<_>>();
    diagnostic::sort(&mut diagnostics);
    diagnostics
}

fn validate_links(vault: &Vault, diagnostics: &mut Vec<Diagnostic>) {
    for note in vault.notes() {
        validate_note_links(vault, note, diagnostics);
    }
}

fn validate_note_links(vault: &Vault, note: &Note, diagnostics: &mut Vec<Diagnostic>) {
    for link in note.wiki_links() {
        match vault.resolve_link(link.target()) {
            ResolvedLink::Broken if vault.external_document_exists(link.target()) => {}
            ResolvedLink::Broken => diagnostics.push(
                Diagnostic::error(
                    DiagnosticCode::BrokenLink,
                    note.rel_path(),
                    Some(link.line),
                    format!("wiki-link `[[{}]]` does not resolve", link.raw),
                )
                .at(link.location.clone()),
            ),
            ResolvedLink::Source { path, ambiguous } => {
                let suggestion = vault
                    .canonical_source_target(link.target(), &path)
                    .map(|target| {
                        format!("; use AST-aware source selector `{target}` for code references")
                    })
                    .unwrap_or_default();
                diagnostics.push(
                    Diagnostic::warning(
                        DiagnosticCode::SourceWikilink,
                        note.rel_path(),
                        Some(link.line),
                        format!(
                            "wiki-link `[[{}]]` targets source `{path}`; Wikilinks are reserved for document references{suggestion}",
                            link.raw
                        ),
                    )
                    .at(link.location.clone()),
                );
                if ambiguous {
                    diagnostics.push(
                        Diagnostic::warning(
                            DiagnosticCode::AmbiguousSourceLink,
                            note.rel_path(),
                            Some(link.line),
                            format!(
                                "wiki-link `[[{}]]` resolves ambiguously; first match is `{path}`",
                                link.raw
                            ),
                        )
                        .at(link.location.clone()),
                    );
                }
            }
            ResolvedLink::Pattern { .. } => {}
            ResolvedLink::Note {
                file_backed,
                portable,
                ..
            } => {
                if !file_backed {
                    let suggestion = portable
                        .map(|target| format!("; use `[[{target}]]` instead"))
                        .unwrap_or_default();
                    diagnostics.push(
                        Diagnostic::error(
                            DiagnosticCode::NonPortableNoteLink,
                            note.rel_path(),
                            Some(link.line),
                            format!(
                                "wiki-link `[[{}]]` resolves through note metadata but does not target an existing markdown file{suggestion}",
                                link.raw
                            ),
                        )
                        .at(link.location.clone()),
                    );
                }
            }
        }
    }
}

fn validate_supersession(vault: &Vault, diagnostics: &mut Vec<Diagnostic>) {
    for (id, note) in vault.decisions() {
        for old_id in note.supersedes() {
            if vault.decision(old_id).is_none() {
                diagnostics.push(Diagnostic::error(
                    DiagnosticCode::UnknownSupersedes,
                    note.rel_path(),
                    None,
                    format!("supersedes references unknown decision `{old_id}`"),
                ));
            }
        }

        for new_id in note.superseded_by() {
            match vault.decision(new_id) {
                None => diagnostics.push(Diagnostic::error(
                    DiagnosticCode::UnknownSupersededBy,
                    note.rel_path(),
                    None,
                    format!("superseded_by references unknown decision `{new_id}`"),
                )),
                Some(new_note) => {
                    if !new_note.supersedes().iter().any(|value| value == id) {
                        diagnostics.push(Diagnostic::error(
                            DiagnosticCode::InconsistentSupersession,
                            note.rel_path(),
                            None,
                            format!("`{new_id}` must list `{id}` in supersedes"),
                        ));
                    }
                }
            }
        }
    }

    for (path, cycle) in supersession_cycles(vault) {
        diagnostics.push(Diagnostic::error(
            DiagnosticCode::SupersessionCycle,
            path,
            None,
            format!("supersession chain is cyclic: {}", cycle.join(" -> ")),
        ));
    }
}

/// Each supersession cycle, with the path of the decision it starts at.
fn supersession_cycles(vault: &Vault) -> Vec<(&str, Vec<&str>)> {
    let mut cycles = Vec::new();
    for (id, note) in vault.decisions() {
        let mut seen = BTreeSet::new();
        let mut stack = Vec::new();
        visit_supersession(vault, (id, note), &mut seen, &mut stack, &mut cycles);
    }
    cycles.sort();
    cycles.dedup();
    cycles
}

fn visit_supersession<'a>(
    vault: &'a Vault,
    (id, note): (&'a str, &'a Note),
    seen: &mut BTreeSet<&'a str>,
    stack: &mut Vec<&'a str>,
    cycles: &mut Vec<(&'a str, Vec<&'a str>)>,
) {
    if let Some(position) = stack.iter().position(|value| *value == id) {
        let mut ids = stack.get(position..).unwrap_or_default().to_vec();
        ids.push(id);
        cycles.push((note.rel_path(), ids));
        return;
    }
    if !seen.insert(id) {
        return;
    }

    stack.push(id);
    for next in note.supersedes() {
        if let Some(next_note) = vault.decision(next) {
            visit_supersession(vault, (next.as_str(), next_note), seen, stack, cycles);
        }
    }
    stack.pop();
}

fn next_command(diagnostics: &[Diagnostic]) -> &'static str {
    if diagnostics
        .iter()
        .any(|diag| diag.is_error() && diag.code() == DiagnosticCode::UnresolvedTarget)
    {
        return "criv watch --once";
    }
    "apply the fixes above, then run `criv check`"
}

fn print_text(diagnostics: &[Diagnostic]) {
    if diagnostics.is_empty() {
        println!("criv check: ok");
        return;
    }

    for diag in diagnostics {
        println!(
            "{}[{}] {}",
            diag.severity().as_str(),
            diag.code(),
            diag.describe()
        );
        println!("  fix: {}", diag.code().fix());
    }
}

fn print_json(diagnostics: &[Diagnostic]) -> Result<()> {
    let diagnostics = diagnostics
        .iter()
        .map(JsonDiagnostic::new)
        .collect::<Vec<_>>();
    let json = serde_json::to_string_pretty(&diagnostics)
        .map_err(|err| CrivError::new(format!("failed to serialize check diagnostics: {err}")))?;
    println!("{json}");
    Ok(())
}

fn print_github(diagnostics: &[Diagnostic]) {
    for diag in diagnostics {
        println!("{}", github_annotation(diag));
    }
}

fn github_annotation(diag: &Diagnostic) -> String {
    let location = diag
        .location()
        .and_then(SourceLocation::github_location)
        .map_or_else(
            || {
                diag.line()
                    .map(|line| format!(",line={line}"))
                    .unwrap_or_default()
            },
            |location| match (location.column, location.end_column) {
                (Some(column), Some(end_column)) => format!(
                    ",line={},col={column},endLine={},endColumn={end_column}",
                    location.line, location.end_line
                ),
                _ => format!(",line={},endLine={}", location.line, location.end_line),
            },
        );
    format!(
        "::{} file={}{},title={}::{}",
        diag.severity().as_str(),
        escape_github_property(diag.path()),
        location,
        escape_github_property(&format!("criv {}", diag.code())),
        escape_github_message(diag.message())
    )
}

fn escape_github_message(value: &str) -> String {
    value
        .replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

fn escape_github_property(value: &str) -> String {
    escape_github_message(value)
        .replace(':', "%3A")
        .replace(',', "%2C")
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;

    use super::*;
    use crate::git::ChangedEntry;

    #[test]
    fn next_command_names_the_repair_criv_can_run() {
        let stale = vec![Diagnostic::error(
            DiagnosticCode::UnresolvedTarget,
            "docs/a.md",
            None,
            "stale",
        )];
        let other = vec![Diagnostic::error(
            DiagnosticCode::BrokenLink,
            "docs/a.md",
            None,
            "missing",
        )];

        assert_eq!(next_command(&stale), "criv watch --once");
        assert!(next_command(&other).contains("criv check"));
    }

    #[test]
    fn json_diagnostics_match_the_editor_fixture() {
        let source: Arc<str> = "# A\n\nSee [[missing]].\n".into();
        let start = source.find("[[").unwrap();
        let located = Diagnostic::error(
            DiagnosticCode::BrokenLink,
            "docs/a.md",
            None,
            "wiki-link `[[missing]]` does not resolve",
        )
        .at(SourceLocation::new(
            Arc::clone(&source),
            start..start + "[[missing]]".len(),
        ));
        let unlocated = Diagnostic::warning(
            DiagnosticCode::SourceWikilink,
            "docs/b.md",
            None,
            "wiki-link `[[src/lib.rs]]` targets source `src/lib.rs`; Wikilinks are reserved for document references",
        );

        let output = serde_json::to_value([&located, &unlocated].map(JsonDiagnostic::new)).unwrap();
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../fixtures/editor/check-diagnostics.v1.json"))
                .unwrap();
        assert_eq!(output, fixture);
    }

    fn changed_set_fixture(entries: Vec<ChangedEntry>) -> ChangedSet {
        ChangedSet {
            entries,
            old_ref: Some("HEAD".into()),
            new: Some(crate::git::Revision::Index),
            basis: "test".into(),
        }
    }

    fn changed_entry(
        status: ChangeStatus,
        path: &str,
        previous_path: Option<&str>,
    ) -> ChangedEntry {
        ChangedEntry {
            status,
            path: path.into(),
            previous_path: previous_path.map(str::to_string),
            old_ref: Some("HEAD".into()),
            new: crate::git::Revision::Index,
        }
    }

    #[test]
    fn changed_scope_keeps_safe_additions_and_modifications_partial() {
        let changes = changed_set_fixture(vec![
            changed_entry(ChangeStatus::Added, "docs/guide.md", None),
            changed_entry(ChangeStatus::Modified, "src/lib.rs", None),
            changed_entry(ChangeStatus::Modified, ".oxfmtrc.json", None),
        ]);

        assert!(!changed_scope_requires_full_check(&changes, "docs/adr/"));
    }

    #[test]
    fn changed_scope_promotes_global_transactions_to_full_check() {
        for entry in [
            changed_entry(ChangeStatus::Deleted, "docs/guide.md", None),
            changed_entry(ChangeStatus::Renamed, "docs/new.md", Some("docs/old.md")),
            changed_entry(ChangeStatus::Modified, "docs/adr/0067-decision.md", None),
            changed_entry(ChangeStatus::Modified, "criv.toml", None),
        ] {
            assert!(changed_scope_requires_full_check(
                &changed_set_fixture(vec![entry]),
                "docs/adr/"
            ));
        }
    }

    #[test]
    fn github_annotation_escapes_workflow_command_data() {
        let diag = Diagnostic::error(
            DiagnosticCode::BrokenLink,
            "docs/a,b:guide.md",
            Some(7),
            "bad % link\r\ntry again",
        );

        assert_eq!(
            github_annotation(&diag),
            "::error file=docs/a%2Cb%3Aguide.md,line=7,title=criv broken-link::bad %25 link%0D%0Atry again"
        );
    }

    #[test]
    fn github_annotation_omits_missing_line() {
        let diag = Diagnostic::warning(
            DiagnosticCode::MissingId,
            "docs/note.md",
            None,
            "missing id",
        );

        assert_eq!(
            github_annotation(&diag),
            "::warning file=docs/note.md,title=criv missing-id::missing id"
        );
        let json = serde_json::to_value(JsonDiagnostic::new(&diag)).unwrap();
        assert!(json["line"].is_null());
        assert!(json.get("range").is_none());
    }

    #[test]
    fn exact_diagnostics_serialize_lsp_ranges_and_github_columns() {
        let source: Arc<str> = Arc::from("é😀bad\n");
        let location = SourceLocation::new(source, 2..6);
        let diagnostic = Diagnostic::error(
            DiagnosticCode::DocumentFormat,
            "docs/unicode.md",
            Some(1),
            "bad emoji",
        )
        .at(location);

        let json = serde_json::to_value(JsonDiagnostic::new(&diagnostic)).unwrap();
        assert_eq!(
            json["range"],
            serde_json::json!({
                "start": { "line": 0, "character": 1 },
                "end": { "line": 0, "character": 3 }
            })
        );
        assert_eq!(
            github_annotation(&diagnostic),
            "::error file=docs/unicode.md,line=1,col=2,endLine=1,endColumn=2,title=criv document-format::bad emoji"
        );
    }

    #[test]
    fn invalid_exact_locations_keep_the_line_only_shape() {
        let diagnostic = Diagnostic::error(
            DiagnosticCode::DocumentFormat,
            "docs/invalid.md",
            Some(1),
            "invalid range",
        )
        .at(SourceLocation::new(Arc::from("short\n"), 20..21));

        let json = serde_json::to_value(JsonDiagnostic::new(&diagnostic)).unwrap();
        assert!(json.get("range").is_none());
        assert_eq!(
            github_annotation(&diagnostic),
            "::error file=docs/invalid.md,line=1,title=criv document-format::invalid range"
        );
    }

    #[test]
    fn multiline_github_annotations_use_lines_without_unsupported_columns() {
        let source: Arc<str> = Arc::from("first\nsecond\n");
        let location = SourceLocation::new(source, 2..9).unwrap();
        let diagnostic = Diagnostic::error(
            DiagnosticCode::BrokenLink,
            "docs/multi.md",
            None,
            "crosses lines",
        )
        .at(Some(location));

        assert_eq!(
            github_annotation(&diagnostic),
            "::error file=docs/multi.md,line=1,endLine=2,title=criv broken-link::crosses lines"
        );
    }

    #[test]
    fn a_supersession_cycle_is_reported() {
        let (_root, vault) = decisions_vault(&[
            (
                "20261117-a.md",
                &decision("DEC-20261117-a", "supersedes: [DEC-20261117-b]", ""),
            ),
            (
                "20261117-b.md",
                &decision("DEC-20261117-b", "supersedes: [DEC-20261117-a]", ""),
            ),
        ]);

        let cycles = validate(&vault)
            .into_iter()
            .filter(|diag| diag.code() == DiagnosticCode::SupersessionCycle)
            .collect::<Vec<_>>();

        assert!(!cycles.is_empty());
    }

    #[test]
    fn supersedes_does_not_require_old_decision_backlink() {
        let old = decision("DEC-20261117-old", "", "");
        let (_root, vault) = decisions_vault(&[
            ("20261117-old.md", &old),
            (
                "20261117-new.md",
                &decision("DEC-20261117-new", "supersedes: [DEC-20261117-old]", ""),
            ),
        ]);

        assert!(
            validate(&vault)
                .iter()
                .all(|diag| diag.code() != DiagnosticCode::InconsistentSupersession)
        );
        let (_root, vault) = decisions_vault(&[(
            "20261117-old.md",
            &decision(
                "DEC-20261117-old",
                "superseded_by: [DEC-20261117-missing]",
                "",
            ),
        )]);
        assert!(
            validate(&vault)
                .iter()
                .any(|diag| diag.code() == DiagnosticCode::UnknownSupersededBy)
        );
    }

    #[test]
    fn metadata_only_note_links_are_non_portable() {
        let (_root, vault) = decisions_vault(&[
            (
                "20261117-local-cli-vault-architecture.md",
                &decision("DEC-20261117-local-cli-vault-architecture", "", ""),
            ),
            (
                "20261117-context.md",
                &decision(
                    "DEC-20261117-context",
                    "",
                    "[[DEC-20261117-local-cli-vault-architecture]]",
                ),
            ),
        ]);

        assert!(
            validate(&vault)
                .iter()
                .any(|diag| diag.code() == DiagnosticCode::NonPortableNoteLink)
        );
    }

    #[test]
    fn file_backed_note_links_are_portable() {
        let (_root, vault) = decisions_vault(&[
            (
                "20261117-local-cli-vault-architecture.md",
                &decision("DEC-20261117-local-cli-vault-architecture", "", ""),
            ),
            (
                "20261117-context.md",
                &decision(
                    "DEC-20261117-context",
                    "",
                    "[[20261117-local-cli-vault-architecture|DEC-20261117-local-cli-vault-architecture]]",
                ),
            ),
        ]);

        assert!(
            validate(&vault)
                .iter()
                .all(|diag| diag.code() != DiagnosticCode::NonPortableNoteLink)
        );
    }

    #[test]
    fn source_wikilinks_are_reported_as_document_portability_issues() {
        let (_root, vault) = source_note_vault("[[src/main.rs#fn:run]]", &[]);

        let diagnostics = validate(&vault);

        assert!(diagnostics.iter().any(|diag| {
            diag.code() == DiagnosticCode::SourceWikilink
                && diag
                    .message()
                    .contains("AST-aware source selector `src/main.rs#fn:run`")
        }));
        assert!(
            diagnostics
                .iter()
                .all(|diag| diag.code() != DiagnosticCode::BrokenLink)
        );
    }

    #[test]
    fn adr_0033_source_wikilinks_remain_compatible_but_warn() {
        let (_root, vault) = source_note_vault("[[source:src/main.rs#run]]", &[]);

        let diagnostics = validate(&vault);

        assert!(diagnostics.iter().any(|diag| {
            diag.code() == DiagnosticCode::SourceWikilink
                && diag
                    .message()
                    .contains("AST-aware source selector `src/main.rs#fn:run`")
        }));
        assert!(
            diagnostics
                .iter()
                .all(|diag| diag.code() != DiagnosticCode::BrokenLink)
        );
    }

    #[test]
    fn typed_source_wikilinks_with_missing_fragments_remain_broken() {
        let (_root, vault) = source_note_vault("[[source:src/main.rs#missing]]", &[]);

        let diagnostics = validate(&vault);

        assert!(
            diagnostics
                .iter()
                .any(|diag| diag.code() == DiagnosticCode::BrokenLink)
        );
        assert!(
            diagnostics
                .iter()
                .all(|diag| diag.code() != DiagnosticCode::SourceWikilink)
        );
    }

    #[test]
    fn ambiguous_legacy_source_wikilinks_retain_both_diagnostics() {
        let (_root, vault) = source_note_vault("[[shared.rs]]", &[]);

        let diagnostics = validate(&vault);

        assert!(
            diagnostics
                .iter()
                .any(|diag| diag.code() == DiagnosticCode::SourceWikilink),
            "{diagnostics:#?}"
        );
        assert!(
            diagnostics
                .iter()
                .any(|diag| diag.code() == DiagnosticCode::AmbiguousSourceLink
                    && diag.message().contains("first match is `")),
            "{diagnostics:#?}"
        );
        assert!(
            diagnostics
                .iter()
                .all(|diag| diag.code() != DiagnosticCode::BrokenLink)
        );
    }

    #[test]
    fn legacy_target_symbols_suggest_ast_aware_selectors() {
        let (_root, vault) = source_note_vault("", &["src/main.rs#run"]);

        let diagnostics = validate(&vault);

        assert!(diagnostics.iter().any(|diag| {
            diag.code() == DiagnosticCode::LegacySourceTarget
                && diag
                    .message()
                    .contains("AST-aware source selector `src/main.rs#fn:run`")
        }));
    }

    #[test]
    fn canonical_ast_aware_target_symbols_do_not_warn() {
        let (_root, vault) = source_note_vault("", &["src/main.rs#fn:run"]);

        let diagnostics = validate(&vault);

        assert!(
            diagnostics
                .iter()
                .all(|diag| diag.code() != DiagnosticCode::LegacySourceTarget)
        );
    }

    #[test]
    fn invalid_frontmatter_is_the_only_metadata_diagnostic_of_its_note() {
        let (_root, vault) = decisions_vault(&[(
            "20261117-broken.md",
            "---\nid: [unclosed\n---\n\n# Broken\n",
        )]);

        let codes = validate(&vault)
            .iter()
            .map(Diagnostic::code)
            .collect::<Vec<_>>();

        assert_eq!(codes, [DiagnosticCode::InvalidFrontmatter]);
    }

    #[test]
    fn pattern_id_collisions_are_reported_across_notes_only() {
        let policy = "governs:\n  - \"**\"\npolicy:\n  patterns:\n    - id: same\n      language: rust\n      pattern: \"fn $NAME() {}\"\n    - id: same\n      language: rust\n      pattern: \"fn $NAME() {}\"";
        let (_root, vault) = decisions_vault(&[
            ("20261117-a.md", &decision("DEC-20261117-a", policy, "")),
            ("20261117-b.md", &decision("DEC-20261117-a", policy, "")),
        ]);

        let collisions = validate(&vault)
            .into_iter()
            .filter(|diag| diag.code() == DiagnosticCode::DuplicatePatternId)
            .map(|diag| (diag.path().to_string(), diag.message().to_string()))
            .collect::<Vec<_>>();

        let message = "pattern id `DEC-20261117-a/same` is declared in multiple notes: docs/decisions/20261117-a.md, docs/decisions/20261117-b.md";
        assert_eq!(
            collisions,
            [
                (
                    "docs/decisions/20261117-a.md".to_string(),
                    message.to_string()
                ),
                (
                    "docs/decisions/20261117-b.md".to_string(),
                    message.to_string()
                ),
            ]
        );

        let (_root, vault) =
            decisions_vault(&[("20261117-a.md", &decision("DEC-20261117-a", policy, ""))]);
        assert!(
            validate(&vault)
                .iter()
                .all(|diag| diag.code() != DiagnosticCode::DuplicatePatternId)
        );
    }

    #[test]
    fn policy_patterns_require_explicit_governs_while_non_code_decisions_do_not() {
        let temp = tempfile::TempDir::new().unwrap();
        let root = temp.path();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("docs/decisions")).unwrap();
        fs::write(root.join("criv.toml"), "[source]\nroots = [\"src\"]\n").unwrap();
        fs::write(root.join("src/main.rs"), "fn run() {}\n").unwrap();
        fs::write(
            root.join("docs/decisions/20261117-process-choice.md"),
            "---\nid: DEC-20261117-process-choice\nkind: decision\ntitle: Process choice\nstatus: accepted\ndate: 2026-11-17\n---\n\n# Process choice\n\n## Context\n\nContext.\n\n## Decision\n\nDecision.\n\n## Consequences\n\nConsequences.\n",
        )
        .unwrap();
        let vault = load(root);
        assert!(validate(&vault).is_empty());
        assert!(vault.governed_files(&vault.notes()[0]).is_empty());

        fs::write(
            root.join("docs/decisions/20261117-unscoped-policy.md"),
            "---\nid: DEC-20261117-unscoped-policy\nkind: decision\ntitle: Unscoped policy\nstatus: accepted\ndate: 2026-11-17\npolicy:\n  patterns:\n    - id: no-println\n      language: rust\n      pattern: \"println!($$$ARGS)\"\n---\n\n# Unscoped policy\n\n## Context\n\nContext.\n\n## Decision\n\nDecision.\n\n## Consequences\n\nConsequences.\n",
        )
        .unwrap();
        let vault = load(root);
        let codes: Vec<_> = validate(&vault).iter().map(Diagnostic::code).collect();
        assert_eq!(codes, [DiagnosticCode::MissingPolicyGoverns]);
    }

    #[test]
    fn an_invalid_governs_glob_is_reported_as_invalid_not_unmatched() {
        let temp = tempfile::TempDir::new().unwrap();
        let root = temp.path();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("docs/decisions")).unwrap();
        fs::write(root.join("criv.toml"), "[source]\nroots = [\"src\"]\n").unwrap();
        fs::write(root.join("src/main.rs"), "fn run() {}\n").unwrap();
        fs::write(
            root.join("docs/decisions/20261117-invalid-glob.md"),
            "---\nid: DEC-20261117-invalid-glob\nkind: decision\ntitle: Invalid Glob\nstatus: accepted\ngoverns:\n  - \"src/[\"\n---\n\n# Invalid Glob\n",
        )
        .unwrap();

        let codes = validate(&load(root))
            .iter()
            .map(Diagnostic::code)
            .collect::<Vec<_>>();

        assert!(codes.contains(&DiagnosticCode::InvalidGlob));
        assert!(!codes.contains(&DiagnosticCode::UnresolvedGoverns));
    }

    #[test]
    fn historical_accepted_decisions_do_not_require_current_source_bindings() {
        let temp = tempfile::TempDir::new().unwrap();
        let root = temp.path();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("docs/decisions")).unwrap();
        fs::write(
            root.join("criv.toml"),
            r#"[source]
roots = ["src"]
"#,
        )
        .unwrap();
        fs::write(root.join("src/current.rs"), "fn current() {}\n").unwrap();
        fs::write(
            root.join("docs/decisions/20261117-old.md"),
            r#"---
id: DEC-20261117-old
kind: decision
title: Old
status: accepted
governs:
  - src/removed.rs
targets:
  symbols:
    - src/removed.rs#fn:removed
  scope:
    - src/removed.rs
---

# Old
"#,
        )
        .unwrap();
        fs::write(
            root.join("docs/decisions/20261118-successor.md"),
            r#"---
id: DEC-20261118-successor
kind: decision
title: Successor
status: accepted
supersedes:
  - DEC-20261117-old
governs:
  - src/current.rs
---

# Successor
"#,
        )
        .unwrap();
        let vault = load(root);

        let diagnostics = validate(&vault);

        assert!(diagnostics.iter().all(|diagnostic| {
            diagnostic.code() != DiagnosticCode::UnresolvedGoverns
                && diagnostic.code() != DiagnosticCode::UnresolvedTarget
                && diagnostic.code() != DiagnosticCode::EmptyTargetScope
        }));
        assert!(publication_blocking_diagnostics(&vault).is_empty());
    }

    #[test]
    fn draft_successor_does_not_suppress_active_governance_failure() {
        let temp = tempfile::TempDir::new().unwrap();
        let root = temp.path();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("docs/decisions")).unwrap();
        fs::write(
            root.join("criv.toml"),
            r#"[source]
roots = ["src"]
"#,
        )
        .unwrap();
        fs::write(root.join("src/current.rs"), "fn current() {}\n").unwrap();
        fs::write(
            root.join("docs/decisions/20261117-old.md"),
            r#"---
id: DEC-20261117-old
kind: decision
title: Old
status: accepted
governs:
  - src/removed.rs
---

# Old
"#,
        )
        .unwrap();
        fs::write(
            root.join("docs/decisions/20261118-draft-successor.md"),
            r#"---
id: DEC-20261118-draft-successor
kind: decision
title: Draft successor
status: draft
supersedes:
  - DEC-20261117-old
governs:
  - src/current.rs
---

# Draft successor
"#,
        )
        .unwrap();
        let vault = load(root);

        let blockers = publication_blocking_diagnostics(&vault);

        assert_eq!(blockers.len(), 1);
        assert_eq!(blockers[0].code(), DiagnosticCode::UnresolvedGoverns);
        assert_eq!(blockers[0].path(), "docs/decisions/20261117-old.md");
    }

    #[test]
    fn check_compiles_each_policy_once_for_definitions_and_violations() {
        let temp = tempfile::TempDir::new().unwrap();
        crate::test_support::copy_fixture_tree(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/policy-scan/two-policies"),
            temp.path(),
        );
        let files = RepositoryFiles::open(temp.path()).unwrap();
        crate::work::reset();

        let diagnostics = validate_all_from(&files).unwrap();

        assert_eq!(
            diagnostics
                .iter()
                .filter(|diag| diag.code() == DiagnosticCode::PolicyViolation)
                .count(),
            4
        );
        assert_eq!(
            crate::work::counts([
                crate::work::Work::PolicyCompilation,
                crate::work::Work::AstParse
            ]),
            [2, 2]
        );
    }

    fn validate(vault: &Vault) -> Vec<Diagnostic> {
        validate_vault(vault).diagnostics
    }

    fn load(root: &Path) -> Vault {
        Vault::load(
            &RepositoryFiles::open(root).unwrap(),
            LoadOptions::default(),
        )
        .unwrap()
    }

    fn decision(id: &str, frontmatter: &str, body: &str) -> String {
        format!("---\nid: {id}\nkind: decision\nstatus: draft\n{frontmatter}\n---\n\n{body}\n")
    }

    /// A documents-only vault with each `(file name, contents)` under
    /// `docs/decisions`.
    fn decisions_vault(notes: &[(&str, &str)]) -> (tempfile::TempDir, Vault) {
        let root = tempfile::TempDir::new().unwrap();
        fs::create_dir_all(root.path().join("docs/decisions")).unwrap();
        for (name, contents) in notes {
            fs::write(root.path().join("docs/decisions").join(name), contents).unwrap();
        }
        let vault = Vault::load(
            &RepositoryFiles::open(root.path()).unwrap(),
            LoadOptions {
                source: crate::vault::SourceLoad::Skip,
                ..LoadOptions::default()
            },
        )
        .unwrap();
        (root, vault)
    }

    fn source_note_vault(body: &str, target_symbols: &[&str]) -> (tempfile::TempDir, Vault) {
        let temp = tempfile::TempDir::new().unwrap();
        let root = temp.path();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("docs/decisions")).unwrap();
        fs::write(
            root.join("criv.toml"),
            r#"
[source]
roots = ["src"]
"#,
        )
        .unwrap();
        fs::write(root.join("src/main.rs"), "fn run() {}\n").unwrap();
        fs::create_dir_all(root.join("src/one")).unwrap();
        fs::create_dir_all(root.join("src/two")).unwrap();
        fs::write(root.join("src/one/shared.rs"), "fn one() {}\n").unwrap();
        fs::write(root.join("src/two/shared.rs"), "fn two() {}\n").unwrap();
        let targets = if target_symbols.is_empty() {
            String::new()
        } else {
            format!(
                "targets:\n  symbols:\n{}\n",
                target_symbols
                    .iter()
                    .map(|target| format!("    - {target}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        };
        fs::write(
            root.join("docs/decisions/README.md"),
            format!(
                r#"---
id: source-note
kind: doc
title: Source Note
{targets}---

# Source Note

{body}
"#
            ),
        )
        .unwrap();
        let vault = load(root);
        (temp, vault)
    }
}
