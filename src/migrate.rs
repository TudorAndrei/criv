//! `criv migrate`: deterministic migration from legacy ADR vaults (`vault.adr`
//! and `ADR-*` records) to generic decision records (`vault.decisions` and
//! `DEC-*`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::Deserialize;
use usage_rs::Args as UsageArgs;

use crate::config::{CONFIG_FILE, Config, LegacyVaultConfig};
use crate::discovery::discover_vault;
use crate::git::{ChangedEntry, ChangedSet, GitRepository, Revision};
use crate::identity::{self, DECISION_INDEX_ID, DECISION_PREFIX};
use crate::install::{self, InstallMode, SkillPublication};
use crate::markdown::{self, LinkTarget};
use crate::repository::RepositoryFiles;
use crate::{CrivError, Result};

const LEGACY_ADR_PREFIX: &str = "ADR-";
const LEGACY_INDEX_ID: &str = "ADR-README";
const INDEX_FILENAME: &str = "README.md";

/// Migrate a legacy ADR vault (`vault.adr` and `ADR-*` records) to generic
/// decision records (`vault.decisions` and `DEC-*`).
#[derive(Debug, Default, UsageArgs)]
pub struct MigrateOptions {
    /// Report the migration plan without modifying files.
    #[usage(long)]
    check: bool,
}

/// The complete deterministic output of migrating a legacy ADR vault.
#[derive(Debug, Clone)]
pub struct MigrationPlan {
    legacy_config: LegacyVaultConfig,
    new_config: Config,
    new_config_text: String,
    /// Migrated files keyed by their new repository-relative path.
    files: BTreeMap<String, Vec<u8>>,
    /// Mapping from each legacy decision file path to its new path.
    decision_moves: BTreeMap<String, String>,
    /// Mapping from each legacy file path (decisions, index, assets) to its new
    /// path.
    all_moves: BTreeMap<String, String>,
}

/// Run `criv migrate [--check]` on the vault rooted at `root`.
pub fn run(root: &Path, options: &MigrateOptions) -> Result<()> {
    let files = crate::config::open_vault(root)?;
    let config_text = files.read_string(Path::new(CONFIG_FILE))?;
    let Some(legacy) = LegacyVaultConfig::parse(&config_text)? else {
        println!("vault already uses generic decision records; nothing to migrate");
        return Ok(());
    };

    let legacy_files = read_legacy_tree(&files, &legacy)?;
    let plan = plan_from_inputs(&config_text, &legacy_files)?;

    if options.check {
        print_plan(&plan, true);
        return Ok(());
    }

    apply_plan(&files, &plan)?;
    let refreshed_skills = refresh_existing_skills(&files)?;
    print_plan(&plan, false);
    for path in refreshed_skills {
        println!("refreshed {path}");
    }
    println!("next: run `criv check` and `criv watch --once`");
    Ok(())
}

/// Verify that a Git transaction transitioning `criv.toml` from legacy
/// `vault.adr` to `vault.decisions` matches the exact deterministic migration
/// of `old_ref`.
///
/// Returns `Ok(None)` when `old_ref` did not use legacy `vault.adr`.
/// Returns `Ok(Some(violations))` when `old_ref` used legacy `vault.adr`,
/// carrying an empty vector when the migration is exact.
pub fn verify_git_migration(
    git: &GitRepository,
    old_ref: &str,
    current_config: &Config,
    changes: &ChangedSet,
) -> Result<Option<VerifiedMigration>> {
    let Some(old_config_file) = git.file(&Revision::Commit(old_ref.to_owned()), CONFIG_FILE)?
    else {
        return Ok(None);
    };
    let old_config_text = String::from_utf8(old_config_file.bytes)
        .map_err(|_| CrivError::new(format!("{CONFIG_FILE} at `{old_ref}` is not UTF-8")))?;
    let Some(legacy) = LegacyVaultConfig::parse(&old_config_text)? else {
        return Ok(None);
    };

    let old_files = git.tree_files_under(old_ref, &legacy.adr_prefix())?;
    let plan = match plan_from_inputs(&old_config_text, &old_files) {
        Ok(plan) => plan,
        Err(error) => {
            return Ok(Some(VerifiedMigration {
                violations: vec![error.to_string()],
                verified_old_paths: BTreeSet::new(),
            }));
        }
    };

    let mut violations = Vec::new();
    if !plan.new_config.same_decision_scope(current_config) {
        violations.push(format!(
            "{CONFIG_FILE} migration moves decisions to `{}/{}`, expected `{}/{}` from `criv migrate`",
            current_config.docs_dir(),
            current_config.decisions_dir(),
            plan.new_config.docs_dir(),
            plan.new_config.decisions_dir(),
        ));
    }

    let target_revision = target_revision(changes);
    let mut verified_old_paths = BTreeSet::new();

    for (old_path, new_path) in &plan.decision_moves {
        let Some(expected_bytes) = plan.files.get(new_path) else {
            continue;
        };
        let Some(revision) = &target_revision else {
            violations.push(format!(
                "{old_path} -> {new_path}: cannot verify migration across multiple commits without a target revision"
            ));
            continue;
        };
        if old_path != new_path && git.file(revision, old_path)?.is_some() {
            violations.push(format!(
                "{old_path}: legacy ADR file still exists after migration to `{new_path}`"
            ));
            continue;
        }
        match git.file(revision, new_path)? {
            None => violations.push(format!(
                "{old_path}: migrated decision is missing at `{new_path}`"
            )),
            Some(actual) if actual.bytes != *expected_bytes => violations.push(format!(
                "{new_path}: migrated decision does not match `criv migrate` output for `{old_path}`"
            )),
            Some(_) => {
                verified_old_paths.insert(old_path.clone());
            }
        }
    }

    Ok(Some(VerifiedMigration {
        violations,
        verified_old_paths,
    }))
}

/// Result of verifying a legacy `vault.adr` -> `vault.decisions` transition in
/// the enforcement gate.
pub struct VerifiedMigration {
    pub(crate) violations: Vec<String>,
    verified_old_paths: BTreeSet<String>,
}

impl VerifiedMigration {
    /// Whether `entry` is a legacy decision change whose migration matched
    /// `criv migrate`'s exact deterministic output.
    pub(crate) fn allows_entry(&self, entry: &ChangedEntry) -> bool {
        let old_path = entry.previous_path.as_deref().unwrap_or(&entry.path);
        self.verified_old_paths.contains(old_path)
    }
}

fn target_revision(changes: &ChangedSet) -> Option<Revision> {
    changes
        .new
        .clone()
        .or_else(|| changes.entries.first().map(|entry| entry.new.clone()))
}

fn read_legacy_tree(
    files: &RepositoryFiles,
    legacy: &LegacyVaultConfig,
) -> Result<BTreeMap<String, Vec<u8>>> {
    let discovered = discover_vault(files.root(), &legacy.adr_root())?;
    let mut tree = BTreeMap::new();
    for path in discovered.markdown.into_iter().chain(discovered.assets) {
        let bytes = files.read(Path::new(&path))?;
        tree.insert(path, bytes);
    }
    Ok(tree)
}

/// Compute the deterministic migration plan from the legacy `criv.toml` text
/// and the files under the legacy ADR directory.
pub fn plan_from_inputs(
    config_text: &str,
    legacy_files: &BTreeMap<String, Vec<u8>>,
) -> Result<MigrationPlan> {
    let legacy_config = LegacyVaultConfig::parse(config_text)?.ok_or_else(|| {
        CrivError::new(format!(
            "{CONFIG_FILE} does not use legacy `vault.adr` configuration"
        ))
    })?;

    let new_decisions_dir = if legacy_config.adr_dir() == "adr" {
        "decisions".to_owned()
    } else {
        legacy_config.adr_dir().to_owned()
    };
    let new_config_text = rewrite_config_toml(config_text, &new_decisions_dir)?;
    let new_config = Config::parse(Some(&new_config_text))?;

    let old_prefix = legacy_config.adr_prefix();
    let new_prefix = new_config.decisions_prefix();
    let old_index_path = format!("{old_prefix}{INDEX_FILENAME}");
    let new_index_path = format!("{new_prefix}{INDEX_FILENAME}");

    let mut records = Vec::new();
    let mut index_file: Option<(String, String)> = None;
    let mut passthrough_files = Vec::new();

    for (path, bytes) in legacy_files {
        if path == &old_index_path {
            let text = String::from_utf8(bytes.clone())
                .map_err(|_| CrivError::new(format!("`{path}` is not valid UTF-8")))?;
            index_file = Some((path.clone(), text));
        } else if legacy_config.is_adr_path(path) {
            let text = String::from_utf8(bytes.clone())
                .map_err(|_| CrivError::new(format!("`{path}` is not valid UTF-8")))?;
            records.push(parse_legacy_decision(path, &text, &new_prefix)?);
        } else if let Some(rest) = path.strip_prefix(&old_prefix) {
            passthrough_files.push((path.clone(), format!("{new_prefix}{rest}"), bytes.clone()));
        }
    }

    // Check for duplicate target ids / paths.
    let mut seen_new_ids: BTreeMap<String, String> = BTreeMap::new();
    for record in &records {
        if let Some(existing) = seen_new_ids.insert(record.new_id.clone(), record.old_path.clone())
        {
            return Err(CrivError::new(format!(
                "migration id collision `{}` between `{existing}` and `{}`; make their titles distinct before migrating",
                record.new_id, record.old_path
            )));
        }
    }

    // Determine which decisions are superseded (historical) so only active
    // decisions with policies and missing governs get `governs: ["**"]`.
    let mut superseded_old_ids = BTreeSet::new();
    for record in &records {
        if record.status.as_deref() == Some("superseded")
            && let Some(old_id) = &record.old_id
        {
            superseded_old_ids.insert(old_id.clone());
        }
        for target in &record.supersedes {
            superseded_old_ids.insert(target.clone());
        }
    }

    let lookup = RewriteLookup::build(&records, &old_prefix, &old_index_path);
    let mut files = BTreeMap::new();
    let mut decision_moves = BTreeMap::new();
    let mut all_moves = BTreeMap::new();

    for record in &records {
        let is_historical = record.status.as_deref() == Some("superseded")
            || record.status.as_deref() == Some("rejected")
            || record
                .old_id
                .as_deref()
                .is_some_and(|id| superseded_old_ids.contains(id));
        let needs_repo_wide_governs =
            !is_historical && record.has_policy_patterns && !record.has_governs;
        let rewritten = rewrite_decision_note(
            &record.text,
            &record.new_id,
            needs_repo_wide_governs,
            &lookup,
        )?;
        files.insert(record.new_path.clone(), rewritten.into_bytes());
        decision_moves.insert(record.old_path.clone(), record.new_path.clone());
        all_moves.insert(record.old_path.clone(), record.new_path.clone());
    }

    if let Some((old_path, text)) = index_file {
        let rewritten = rewrite_index_note(&text, &lookup);
        files.insert(new_index_path.clone(), rewritten.into_bytes());
        all_moves.insert(old_path, new_index_path);
    }

    for (old_path, new_path, bytes) in passthrough_files {
        files.insert(new_path.clone(), bytes);
        all_moves.insert(old_path, new_path);
    }

    Ok(MigrationPlan {
        legacy_config,
        new_config,
        new_config_text,
        files,
        decision_moves,
        all_moves,
    })
}

struct LegacyRecord {
    old_path: String,
    old_stem: String,
    old_id: Option<String>,
    new_id: String,
    new_stem: String,
    new_path: String,
    status: Option<String>,
    supersedes: Vec<String>,
    has_governs: bool,
    has_policy_patterns: bool,
    text: String,
}

#[derive(Debug, Default, Deserialize)]
struct LegacyFrontmatter {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    date: Option<serde_norway::Value>,
    #[serde(default)]
    supersedes: Vec<String>,
    #[serde(default)]
    governs: Vec<String>,
    #[serde(default)]
    policy: Option<LegacyPolicy>,
}

#[derive(Debug, Default, Deserialize)]
struct LegacyPolicy {
    #[serde(default)]
    patterns: Vec<serde_norway::Value>,
}

fn parse_legacy_decision(path: &str, text: &str, new_prefix: &str) -> Result<LegacyRecord> {
    let frontmatter = markdown::split_frontmatter(text)
        .ok_or_else(|| CrivError::new(format!("`{path}` has no YAML frontmatter to migrate")))?;
    let parsed: LegacyFrontmatter = serde_norway::from_str(frontmatter.yaml).map_err(|err| {
        CrivError::new(format!("`{path}` frontmatter could not be parsed: {err}"))
    })?;
    let title = parsed
        .title
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            CrivError::new(format!(
                "`{path}` is missing a non-empty `title` required to compute its decision id"
            ))
        })?;
    let date = extract_decision_date(path, parsed.id.as_deref(), parsed.date.as_ref())?;
    let new_id = identity::dated_decision_id(&date, title)
        .map_err(|reason| CrivError::new(format!("`{path}`: {reason}")))?;
    let new_stem = new_id
        .strip_prefix(DECISION_PREFIX)
        .unwrap_or(&new_id)
        .to_owned();
    let new_path = format!("{new_prefix}{new_stem}.md");
    let old_stem = Path::new(path)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default()
        .to_owned();
    let has_policy_patterns = parsed
        .policy
        .is_some_and(|policy| !policy.patterns.is_empty());

    Ok(LegacyRecord {
        old_path: path.to_owned(),
        old_stem,
        old_id: parsed.id.map(|id| id.trim().to_owned()),
        new_id,
        new_stem,
        new_path,
        status: parsed.status.map(|status| status.trim().to_owned()),
        supersedes: parsed.supersedes,
        has_governs: !parsed.governs.is_empty(),
        has_policy_patterns,
        text: text.to_owned(),
    })
}

fn extract_decision_date(
    path: &str,
    old_id: Option<&str>,
    date_value: Option<&serde_norway::Value>,
) -> Result<String> {
    if let Some(id) = old_id
        && let Some(dated) = dated_prefix_of_id(id)
    {
        return Ok(dated.to_owned());
    }
    if let Some(value) = date_value
        && let Some(raw) = yaml_scalar_text(value)
        && let Some(compact) = compact_date(&raw)
    {
        return Ok(compact);
    }
    Err(CrivError::new(format!(
        "`{path}` has no valid `date` (expected YYYY-MM-DD) to build a dated decision id"
    )))
}

fn dated_prefix_of_id(id: &str) -> Option<&str> {
    let rest = id
        .strip_prefix(LEGACY_ADR_PREFIX)
        .or_else(|| id.strip_prefix(DECISION_PREFIX))?;
    let (date, slug) = rest.split_once('-')?;
    (identity::is_civil_date(date) && identity::is_dated_slug(slug)).then_some(date)
}

fn yaml_scalar_text(value: &serde_norway::Value) -> Option<String> {
    match value {
        serde_norway::Value::String(text) => Some(text.trim().to_owned()),
        serde_norway::Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn compact_date(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if identity::is_civil_date(trimmed) {
        return Some(trimmed.to_owned());
    }
    let compact: String = trimmed.chars().filter(|ch| *ch != '-').collect();
    (trimmed.len() == 10
        && trimmed.as_bytes().get(4) == Some(&b'-')
        && trimmed.as_bytes().get(7) == Some(&b'-')
        && identity::is_civil_date(&compact))
    .then_some(compact)
}

#[derive(Debug, Clone)]
struct TargetEntry {
    old_id: String,
    new_id: String,
    new_stem: String,
}

struct RewriteLookup {
    id_map: BTreeMap<String, String>,
    by_old_id: BTreeMap<String, TargetEntry>,
    by_old_stem: BTreeMap<String, TargetEntry>,
    by_old_path: BTreeMap<String, TargetEntry>,
    old_prefix_lower: String,
    old_index_path_lower: String,
}

impl RewriteLookup {
    fn build(records: &[LegacyRecord], old_prefix: &str, old_index_path: &str) -> Self {
        let mut id_map = BTreeMap::new();
        let mut by_old_id = BTreeMap::new();
        let mut by_old_stem = BTreeMap::new();
        let mut by_old_path = BTreeMap::new();
        id_map.insert(LEGACY_INDEX_ID.to_owned(), DECISION_INDEX_ID.to_owned());

        for record in records {
            let old_id = record
                .old_id
                .clone()
                .unwrap_or_else(|| record.old_stem.clone());
            id_map.insert(old_id.clone(), record.new_id.clone());
            let entry = TargetEntry {
                old_id: old_id.clone(),
                new_id: record.new_id.clone(),
                new_stem: record.new_stem.clone(),
            };
            by_old_id.insert(old_id.to_lowercase(), entry.clone());
            by_old_stem.insert(record.old_stem.to_lowercase(), entry.clone());
            let path_lower = record.old_path.to_lowercase();
            if let Some(without_md) = path_lower.strip_suffix(".md") {
                by_old_path.insert(without_md.to_owned(), entry.clone());
            }
            by_old_path.insert(path_lower, entry);
        }

        Self {
            id_map,
            by_old_id,
            by_old_stem,
            by_old_path,
            old_prefix_lower: old_prefix.to_lowercase(),
            old_index_path_lower: old_index_path.to_lowercase(),
        }
    }

    fn resolve_target(&self, target_base: &str) -> Option<(TargetMatchKind, &TargetEntry)> {
        let trimmed = target_base.trim();
        let normalized = trimmed.strip_prefix("./").unwrap_or(trimmed).to_lowercase();
        if let Some(entry) = self.by_old_id.get(&normalized) {
            return Some((TargetMatchKind::OldId, entry));
        }
        let without_md = normalized.strip_suffix(".md").unwrap_or(&normalized);
        if let Some(entry) = self.by_old_path.get(&normalized) {
            return Some((TargetMatchKind::FileOrStem, entry));
        }
        if let Some(entry) = self.by_old_stem.get(without_md) {
            return Some((TargetMatchKind::FileOrStem, entry));
        }
        None
    }

    fn is_legacy_index(&self, target_base: &str) -> bool {
        let trimmed = target_base.trim();
        let normalized = trimmed.strip_prefix("./").unwrap_or(trimmed).to_lowercase();
        normalized == LEGACY_INDEX_ID.to_lowercase()
            || normalized == self.old_index_path_lower
            || self
                .old_index_path_lower
                .strip_suffix(".md")
                .is_some_and(|without_md| normalized == without_md)
            || (!self.old_prefix_lower.is_empty()
                && normalized == format!("{}readme", self.old_prefix_lower))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TargetMatchKind {
    OldId,
    FileOrStem,
}

fn rewrite_config_toml(config_text: &str, new_decisions_dir: &str) -> Result<String> {
    let mut output = String::with_capacity(config_text.len().saturating_add(16));
    let mut in_vault = false;
    let mut replaced = false;

    for segment in config_text.split_inclusive('\n') {
        let (line, ending) = split_line_ending(segment);
        let trimmed = line.trim();
        if trimmed.starts_with('[') && !trimmed.starts_with("[[") {
            let header = trimmed.split('#').next().unwrap_or(trimmed).trim();
            in_vault = header == "[vault]";
        } else if trimmed.starts_with("[[") {
            in_vault = false;
        } else if in_vault
            && !replaced
            && let Some(rewritten) = rewrite_vault_adr_line(line, new_decisions_dir)
        {
            output.push_str(&rewritten);
            output.push_str(ending);
            replaced = true;
            continue;
        }
        output.push_str(line);
        output.push_str(ending);
    }

    if !replaced {
        return Err(CrivError::new(format!(
            "{CONFIG_FILE} has no `adr = ...` entry under `[vault]` to migrate"
        )));
    }
    Ok(output)
}

fn rewrite_vault_adr_line(line: &str, new_decisions_dir: &str) -> Option<String> {
    let indent_len = line.len().saturating_sub(line.trim_start().len());
    let indent = line.get(..indent_len)?;
    let rest = line.get(indent_len..)?;
    let after_key = rest.strip_prefix("adr")?;
    let after_space = after_key.trim_start();
    let after_eq = after_space.strip_prefix('=')?;
    let comment = after_eq
        .find('#')
        .and_then(|index| after_eq.get(index..))
        .map(|comment| format!(" {comment}"))
        .unwrap_or_default();
    Some(format!(
        "{indent}decisions = {new_decisions_dir:?}{comment}"
    ))
}

fn rewrite_decision_note(
    text: &str,
    new_id: &str,
    add_repo_wide_governs: bool,
    lookup: &RewriteLookup,
) -> Result<String> {
    let (open, fm, close, body) = split_note_parts(text)
        .ok_or_else(|| CrivError::new("decision note has no closed YAML frontmatter"))?;
    let new_fm = rewrite_frontmatter(fm, new_id, add_repo_wide_governs, lookup);
    let new_body = rewrite_body_links(body, lookup);
    Ok(format!("{open}{new_fm}{close}{new_body}"))
}

fn rewrite_index_note(text: &str, lookup: &RewriteLookup) -> String {
    if let Some((open, fm, close, body)) = split_note_parts(text) {
        let new_fm = rewrite_frontmatter(fm, DECISION_INDEX_ID, false, lookup);
        let new_body = rewrite_body_links(body, lookup);
        format!("{open}{new_fm}{close}{new_body}")
    } else {
        rewrite_body_links(text, lookup)
    }
}

/// Split a Markdown note with frontmatter into `(opening_fence, fm_text,
/// closing_fence, body)` preserving exact line endings.
fn split_note_parts(text: &str) -> Option<(&str, &str, &str, &str)> {
    let first_end = text
        .find('\n')
        .map_or(text.len(), |idx| idx.saturating_add(1));
    let open = text.get(..first_end)?;
    if open.trim_end_matches(['\r', '\n']) != "---" {
        return None;
    }
    let mut offset = first_end;
    while let Some(rest) = text.get(offset..) {
        if rest.is_empty() {
            break;
        }
        let line_len = rest
            .find('\n')
            .map_or(rest.len(), |idx| idx.saturating_add(1));
        let line = rest.get(..line_len)?;
        let line_trimmed = line.trim_end_matches(['\r', '\n']);
        if line_trimmed == "---" || line_trimmed == "..." {
            let fm = text.get(first_end..offset)?;
            let body = text.get(offset.saturating_add(line_len)..)?;
            return Some((open, fm, line, body));
        }
        offset = offset.saturating_add(line_len);
    }
    None
}

fn rewrite_frontmatter(
    fm: &str,
    new_id: &str,
    add_repo_wide_governs: bool,
    lookup: &RewriteLookup,
) -> String {
    let newline = if fm.contains("\r\n") { "\r\n" } else { "\n" };
    let mut output = String::with_capacity(fm.len().saturating_add(64));
    let mut current_key: Option<String> = None;
    let mut block_scalar_indent: Option<usize> = None;
    let mut inserted_governs = false;

    for segment in fm.split_inclusive('\n') {
        let (line, ending) = split_line_ending(segment);
        let indent = line.len().saturating_sub(line.trim_start().len());
        let trimmed = line.trim();

        if let Some(min_indent) = block_scalar_indent {
            if !trimmed.is_empty() && indent <= min_indent {
                block_scalar_indent = None;
            } else {
                output.push_str(line);
                output.push_str(ending);
                continue;
            }
        }

        if indent == 0
            && !trimmed.is_empty()
            && !trimmed.starts_with('#')
            && let Some((key, value)) = trimmed.split_once(':')
        {
            let key = key.trim();
            current_key = Some(key.to_owned());

            if add_repo_wide_governs && !inserted_governs && key == "policy" {
                output.push_str("governs:");
                output.push_str(newline);
                output.push_str("  - \"**\"");
                output.push_str(newline);
                inserted_governs = true;
            }

            if key == "id" {
                output.push_str("id: ");
                output.push_str(new_id);
                output.push_str(ending);
                continue;
            }

            if matches!(key, "supersedes" | "superseded_by") && !value.trim().is_empty() {
                let rewritten_value = rewrite_inline_id_list(value, lookup);
                output.push_str(key);
                output.push(':');
                output.push_str(&rewritten_value);
                output.push_str(ending);
                continue;
            }
        }

        if is_block_scalar_header(trimmed) {
            block_scalar_indent = Some(indent);
            output.push_str(line);
            output.push_str(ending);
            continue;
        }

        match current_key.as_deref() {
            Some("supersedes" | "superseded_by") => {
                let rewritten = rewrite_sequence_id_line(line, lookup);
                output.push_str(&rewritten);
                output.push_str(ending);
            }
            Some("targets") => {
                let rewritten = rewrite_target_pattern_line(line, lookup);
                output.push_str(&rewritten);
                output.push_str(ending);
            }
            _ => {
                output.push_str(line);
                output.push_str(ending);
            }
        }
    }

    if add_repo_wide_governs && !inserted_governs {
        output.push_str("governs:");
        output.push_str(newline);
        output.push_str("  - \"**\"");
        output.push_str(newline);
    }

    output
}

fn is_block_scalar_header(trimmed: &str) -> bool {
    let Some((_, value)) = trimmed.split_once(':') else {
        return false;
    };
    let value = value.trim();
    matches!(value, "|" | "|-" | "|+" | ">" | ">-" | ">+")
}

fn rewrite_sequence_id_line(line: &str, lookup: &RewriteLookup) -> String {
    let Some(dash_index) = line.find('-') else {
        return line.to_owned();
    };
    let prefix = line.get(..dash_index).unwrap_or_default();
    if !prefix.trim().is_empty() {
        return line.to_owned();
    }
    let after_dash = line.get(dash_index.saturating_add(1)..).unwrap_or_default();
    let trimmed = after_dash.trim();
    let (unquoted, quote) = strip_quotes(trimmed);
    let Some(new_id) = lookup.id_map.get(unquoted) else {
        return line.to_owned();
    };
    let rendered = wrap_quotes(new_id, quote);
    format!("{prefix}- {rendered}")
}

fn wrap_quotes(value: &str, quote: Option<char>) -> String {
    quote.map_or_else(|| value.to_owned(), |ch| format!("{ch}{value}{ch}"))
}

fn rewrite_inline_id_list(value: &str, lookup: &RewriteLookup) -> String {
    let trimmed = value.trim();
    let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
        let (unquoted, quote) = strip_quotes(trimmed);
        return lookup.id_map.get(unquoted).map_or_else(
            || value.to_owned(),
            |new_id| format!(" {}", wrap_quotes(new_id, quote)),
        );
    };
    let items = inner
        .split(',')
        .map(|item| {
            let trimmed = item.trim();
            let (unquoted, quote) = strip_quotes(trimmed);
            lookup
                .id_map
                .get(unquoted)
                .map_or_else(|| trimmed.to_owned(), |new_id| wrap_quotes(new_id, quote))
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!(" [{items}]")
}

fn rewrite_target_pattern_line(line: &str, lookup: &RewriteLookup) -> String {
    let Some(ref_pos) = line.find("ref:") else {
        return line.to_owned();
    };
    let before = line.get(..ref_pos.saturating_add(4)).unwrap_or_default();
    let after = line.get(ref_pos.saturating_add(4)..).unwrap_or_default();
    let leading_ws_len = after.len().saturating_sub(after.trim_start().len());
    let leading_ws = after.get(..leading_ws_len).unwrap_or_default();
    let rest = after.get(leading_ws_len..).unwrap_or_default();
    let token_end = rest
        .find(|ch: char| ch == '}' || ch == ',' || ch.is_whitespace())
        .unwrap_or(rest.len());
    let token = rest.get(..token_end).unwrap_or_default();
    let tail = rest.get(token_end..).unwrap_or_default();
    let (unquoted, quote) = strip_quotes(token);
    let Some((owner_id, local_id)) = unquoted.split_once('/') else {
        return line.to_owned();
    };
    let Some(new_owner_id) = lookup.id_map.get(owner_id) else {
        return line.to_owned();
    };
    let replaced = wrap_quotes(&format!("{new_owner_id}/{local_id}"), quote);
    format!("{before}{leading_ws}{replaced}{tail}")
}

fn strip_quotes(value: &str) -> (&str, Option<char>) {
    value
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .map_or_else(
            || {
                value
                    .strip_prefix('\'')
                    .and_then(|s| s.strip_suffix('\''))
                    .map_or((value, None), |inner| (inner, Some('\'')))
            },
            |inner| (inner, Some('"')),
        )
}

fn rewrite_body_links(body: &str, lookup: &RewriteLookup) -> String {
    let links = markdown::find_wiki_links_with_lines(body);
    if links.is_empty() {
        return body.to_owned();
    }
    let mut output = String::with_capacity(body.len().saturating_add(64));
    let mut cursor = 0;
    for (_, raw_body, outer) in links {
        if outer.start < cursor {
            continue;
        }
        output.push_str(body.get(cursor..outer.start).unwrap_or_default());
        if let Some(rewritten) = rewrite_wiki_link(&raw_body, lookup) {
            output.push_str("[[");
            output.push_str(&rewritten);
            output.push_str("]]");
        } else {
            output.push_str(body.get(outer.clone()).unwrap_or_default());
        }
        cursor = outer.end;
    }
    output.push_str(body.get(cursor..).unwrap_or_default());
    output
}

fn rewrite_wiki_link(raw_body: &str, lookup: &RewriteLookup) -> Option<String> {
    let (target_raw, alias_raw) = markdown::split_alias(raw_body);
    let target = target_raw.trim();

    // Case 1: pattern match link (`match:<id>/<local>` or `<note>#match:<id>/<local>`).
    if let Some(pattern) = LinkTarget::parse(raw_body).pattern_id() {
        return rewrite_pattern_wiki_link(target, pattern, alias_raw, lookup);
    }

    // Case 2: legacy index note link (`ADR-README`, `docs/adr/README.md`).
    let (target_base, fragment) = markdown::split_fragment(target);
    if lookup.is_legacy_index(target_base) {
        let mut rewritten = "README".to_owned();
        if let Some(fragment) = fragment {
            rewritten.push('#');
            rewritten.push_str(fragment);
        }
        if let Some(alias) = alias_raw {
            let trimmed_alias = alias.trim();
            let new_alias = if trimmed_alias.eq_ignore_ascii_case(LEGACY_INDEX_ID) {
                DECISION_INDEX_ID
            } else {
                alias
            };
            rewritten.push('|');
            rewritten.push_str(new_alias);
        } else if target_base.trim().eq_ignore_ascii_case(LEGACY_INDEX_ID) {
            rewritten.push('|');
            rewritten.push_str(DECISION_INDEX_ID);
        }
        return Some(rewritten);
    }

    // Case 3: migrated decision note link.
    let (match_kind, entry) = lookup.resolve_target(target_base)?;
    let mut rewritten = entry.new_stem.clone();
    if let Some(fragment) = fragment {
        rewritten.push('#');
        rewritten.push_str(fragment);
    }
    match alias_raw {
        Some(alias) => {
            rewritten.push('|');
            rewritten.push_str(&rewrite_alias(alias, entry));
        }
        None if match_kind == TargetMatchKind::OldId => {
            rewritten.push('|');
            rewritten.push_str(&entry.new_id);
            if let Some(fragment) = fragment {
                rewritten.push('#');
                rewritten.push_str(fragment);
            }
        }
        None => {}
    }
    Some(rewritten)
}

fn rewrite_pattern_wiki_link(
    target: &str,
    pattern: &str,
    alias_raw: Option<&str>,
    lookup: &RewriteLookup,
) -> Option<String> {
    let (owner_id, local_id) = pattern.split_once('/')?;
    let new_owner_id = lookup.id_map.get(owner_id)?;
    let new_pattern = format!("{new_owner_id}/{local_id}");

    let new_target = if target.starts_with("match:") {
        format!("match:{new_pattern}")
    } else if let Some((note_part, _)) = target.split_once("#match:") {
        let new_note = lookup
            .resolve_target(note_part)
            .map_or_else(|| note_part.to_owned(), |(_, entry)| entry.new_stem.clone());
        format!("{new_note}#match:{new_pattern}")
    } else {
        return None;
    };

    let mut rewritten = new_target;
    if let Some(alias) = alias_raw {
        let trimmed = alias.trim();
        let new_alias = if trimmed == pattern {
            new_pattern
        } else if trimmed == owner_id {
            new_owner_id.clone()
        } else {
            alias.to_owned()
        };
        rewritten.push('|');
        rewritten.push_str(&new_alias);
    }
    Some(rewritten)
}

fn rewrite_alias(alias: &str, entry: &TargetEntry) -> String {
    let trimmed = alias.trim();
    if trimmed.eq_ignore_ascii_case(&entry.old_id) {
        return entry.new_id.clone();
    }
    if let Some((prefix, fragment)) = trimmed.split_once('#')
        && prefix.eq_ignore_ascii_case(&entry.old_id)
    {
        return format!("{}#{fragment}", entry.new_id);
    }
    alias.to_owned()
}

fn split_line_ending(segment: &str) -> (&str, &str) {
    segment.strip_suffix("\r\n").map_or_else(
        || {
            segment
                .strip_suffix('\n')
                .map_or((segment, ""), |line| (line, "\n"))
        },
        |line| (line, "\r\n"),
    )
}

fn apply_plan(files: &RepositoryFiles, plan: &MigrationPlan) -> Result<()> {
    let scope = files.write_scope(Path::new("."))?;
    let old_paths: BTreeSet<&str> = plan.all_moves.keys().map(String::as_str).collect();
    let new_paths: BTreeSet<&str> = plan.files.keys().map(String::as_str).collect();

    // Refuse to overwrite an unrelated file at any migration destination.
    for new_path in &new_paths {
        if !old_paths.contains(new_path) && files.file_exists(Path::new(new_path))? {
            return Err(CrivError::new(format!(
                "migration target `{new_path}` already exists and is not part of the legacy vault"
            )));
        }
    }

    scope.create_dir(Path::new(&plan.new_config.decisions_root()))?;

    // Write every migrated file atomically.
    for (new_path, bytes) in &plan.files {
        if let Some(parent) = Path::new(new_path).parent()
            && !parent.as_os_str().is_empty()
        {
            scope.create_dir(parent)?;
        }
        scope.write_atomic_bytes(Path::new(new_path), bytes)?;
    }

    // Update criv.toml.
    scope.write_atomic(Path::new(CONFIG_FILE), &plan.new_config_text)?;

    // Remove legacy paths that moved to a different location.
    let mut dirs_to_prune = BTreeSet::new();
    for old_path in &old_paths {
        if !new_paths.contains(old_path) {
            scope.remove_file(Path::new(old_path))?;
            let mut parent = Path::new(old_path).parent();
            while let Some(dir) = parent {
                if dir.as_os_str().is_empty() {
                    break;
                }
                if let Some(dir_str) = dir.to_str() {
                    dirs_to_prune.insert(dir_str.to_owned());
                }
                parent = dir.parent();
            }
        }
    }

    // Remove empty legacy directories deepest-first.
    let mut dirs: Vec<String> = dirs_to_prune.into_iter().collect();
    dirs.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    let new_root = plan.new_config.decisions_root();
    for dir in dirs {
        if dir == new_root || dir == plan.legacy_config.docs_dir() {
            continue;
        }
        let _ = scope.remove_empty_dir(Path::new(&dir));
    }

    Ok(())
}

fn refresh_existing_skills(files: &RepositoryFiles) -> Result<Vec<String>> {
    if !files.directory_exists(Path::new(".agents/skills"))? {
        return Ok(Vec::new());
    }
    let report = install::install_skills(files, InstallMode::Refresh)?;
    Ok(report
        .skill_publications()
        .iter()
        .filter(|fact| fact.publication == SkillPublication::Refreshed)
        .map(|fact| fact.path.clone())
        .collect())
}

fn print_plan(plan: &MigrationPlan, check_only: bool) {
    let verb = if check_only {
        "would migrate"
    } else {
        "migrated"
    };
    println!(
        "{verb} {} decision(s): `{}/{}` -> `{}/{}`",
        plan.decision_moves.len(),
        plan.legacy_config.docs_dir(),
        plan.legacy_config.adr_dir(),
        plan.new_config.docs_dir(),
        plan.new_config.decisions_dir(),
    );
    for (old_path, new_path) in &plan.all_moves {
        println!("  {old_path} -> {new_path}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_legacy_and_dated_adrs_links_policies_and_config() {
        let config = "[vault]\ndocs = \"docs\"\nadr = \"adr\"\n\n[source]\nroots = [\"src\"]\n";
        let mut files = BTreeMap::new();
        files.insert(
            "docs/adr/README.md".into(),
            b"---\nid: ADR-README\nkind: doc\ntitle: Architectural Decisions\n---\n\n- [[0001-first-choice|ADR-0001]]\n- [[20261117-second-choice|ADR-20261117-second-choice]]\n"
                .to_vec(),
        );
        files.insert(
            "docs/adr/0001-first-choice.md".into(),
            b"---\nid: ADR-0001\nkind: decision\ntitle: First Choice\nstatus: accepted\ndate: 2026-07-01\npolicy:\n  patterns:\n    - id: no-println\n      language: rust\n      pattern: println!($$$)\n---\n\n# First Choice\n\n## Context\n\nOld.\n\n## Decision\n\nUse [[match:ADR-0001/no-println]].\n\n## Consequences\n\nDone.\n"
                .to_vec(),
        );
        files.insert(
            "docs/adr/20261117-second-choice.md".into(),
            b"---\nid: ADR-20261117-second-choice\nkind: decision\ntitle: Second Choice\nstatus: accepted\ndate: 2026-11-17\nsupersedes:\n  - ADR-0001\ngoverns:\n  - src/lib.rs\n---\n\n# Second Choice\n\n## Context\n\nReplaces [[0001-first-choice|ADR-0001]] and [[ADR-0001]] and `[[ADR-0001]]`.\n\n## Decision\n\nKeep [[match:ADR-0001/no-println]].\n\n## Consequences\n\nClean.\n"
                .to_vec(),
        );

        let plan = plan_from_inputs(config, &files).unwrap();
        assert_eq!(plan.new_config.decisions_dir(), "decisions");
        assert!(plan.new_config_text.contains("decisions = \"decisions\""));
        assert!(!plan.new_config_text.contains("adr ="));

        let first =
            String::from_utf8(plan.files["docs/decisions/20260701-first-choice.md"].clone())
                .unwrap();
        assert!(first.contains("id: DEC-20260701-first-choice\n"));
        // ADR-0001 is superseded by ADR-20261117-second-choice, so no governs added.
        assert!(!first.contains("governs:"));
        assert!(first.contains("[[match:DEC-20260701-first-choice/no-println]]"));

        let second =
            String::from_utf8(plan.files["docs/decisions/20261117-second-choice.md"].clone())
                .unwrap();
        assert!(second.contains("id: DEC-20261117-second-choice\n"));
        assert!(second.contains("  - DEC-20260701-first-choice\n"));
        assert!(second.contains(
            "Replaces [[20260701-first-choice|DEC-20260701-first-choice]] and [[20260701-first-choice|DEC-20260701-first-choice]] and `[[ADR-0001]]`."
        ));
        assert!(second.contains("[[match:DEC-20260701-first-choice/no-println]]"));

        let readme = String::from_utf8(plan.files["docs/decisions/README.md"].clone()).unwrap();
        assert!(readme.contains("id: DEC-README\n"));
        assert!(readme.contains("[[20260701-first-choice|DEC-20260701-first-choice]]"));
        assert!(readme.contains("[[20261117-second-choice|DEC-20261117-second-choice]]"));
    }

    #[test]
    fn adds_explicit_repo_wide_governs_to_active_policy_without_governs() {
        let config = "[vault]\ndocs = \"docs\"\nadr = \"adr\"\n";
        let mut files = BTreeMap::new();
        files.insert(
            "docs/adr/0001-rule.md".into(),
            b"---\nid: ADR-0001\nkind: decision\ntitle: Rule\nstatus: accepted\ndate: 2026-07-01\npolicy:\n  patterns:\n    - id: no-println\n      language: rust\n      pattern: println!($$$)\n---\n\n# Rule\n\n## Context\n\n## Decision\n\n## Consequences\n"
                .to_vec(),
        );
        let plan = plan_from_inputs(config, &files).unwrap();
        let migrated =
            String::from_utf8(plan.files["docs/decisions/20260701-rule.md"].clone()).unwrap();
        assert!(migrated.contains("governs:\n  - \"**\"\npolicy:"));
    }

    #[test]
    fn preserves_custom_non_adr_directory_name() {
        let config = "[vault]\ndocs = \"docs\"\nadr = \"records\"\n";
        let mut files = BTreeMap::new();
        files.insert(
            "docs/records/0001-rule.md".into(),
            b"---\nid: ADR-0001\nkind: decision\ntitle: Rule\nstatus: accepted\ndate: 2026-07-01\n---\n\n# Rule\n\n## Context\n\n## Decision\n\n## Consequences\n"
                .to_vec(),
        );
        let plan = plan_from_inputs(config, &files).unwrap();
        assert_eq!(plan.new_config.decisions_dir(), "records");
        assert!(plan.files.contains_key("docs/records/20260701-rule.md"));
    }

    #[test]
    fn fails_cleanly_on_missing_date_or_collision() {
        let config = "[vault]\ndocs = \"docs\"\nadr = \"adr\"\n";
        let mut missing_date = BTreeMap::new();
        missing_date.insert(
            "docs/adr/0001-rule.md".into(),
            b"---\nid: ADR-0001\nkind: decision\ntitle: Rule\nstatus: accepted\n---\n\n# Rule\n"
                .to_vec(),
        );
        let err = plan_from_inputs(config, &missing_date).unwrap_err();
        assert!(err.to_string().contains("no valid `date`"), "{err}");

        let mut collision = BTreeMap::new();
        for path in ["docs/adr/0001-same.md", "docs/adr/0002-same.md"] {
            collision.insert(
                path.into(),
                b"---\nid: ADR-0001\nkind: decision\ntitle: Same\nstatus: accepted\ndate: 2026-07-01\n---\n\n# Same\n"
                    .to_vec(),
            );
        }
        let err = plan_from_inputs(config, &collision).unwrap_err();
        assert!(err.to_string().contains("collision"), "{err}");
    }
}
