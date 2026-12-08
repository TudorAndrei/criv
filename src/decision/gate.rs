//! The decision gate that enforcement runs on a changed set: published
//! decisions are immutable, except proven source-rename reconciliations,
//! exact portable-link rewrites, and exact `criv migrate` transitions.

use std::collections::BTreeMap;

use super::receipt::{self, Receipt, SourceReceipt};
use crate::config::{CONFIG_FILE, Config, Stage};
use crate::git::{ChangeStatus, ChangedEntry, ChangedSet, GitRepository, Revision};
use crate::identity::DecisionId;
use crate::markdown;
use crate::migrate::{self, VerifiedMigration};
use crate::repository::RepositoryFiles;

/// Validate the complete selected decision transaction in enforcement order.
pub fn change_violations(
    files: &RepositoryFiles,
    git: Option<&GitRepository>,
    config: &Config,
    changes: Option<&ChangedSet>,
    stage: Stage,
) -> Vec<String> {
    let Some(git) = git else {
        return immutability_violations(config, changes, |_| false);
    };
    let gate = Gate {
        git,
        changes,
        stage,
        renames: changes
            .and_then(|changes| receipt::composed_renames(&changes.entries).ok())
            .unwrap_or_default(),
    };
    let migration = gate.verify_migration(config);
    let proof = gate.proof(&SourceReceipt::read(files));
    let mut violations = immutability_violations(config, changes, |entry| {
        proof.staged
            || gate.allows(entry)
            || migration
                .as_ref()
                .is_some_and(|verified| verified.allows_entry(entry))
            || (stage == Stage::Ci && gate.is_branch_local_ci_change(entry))
    });
    violations.extend(proof.failure);
    match migration {
        Some(verified) => violations.extend(verified.violations),
        None => violations.extend(gate.scope_violation(config)),
    }
    violations
}

struct Gate<'a> {
    git: &'a GitRepository,
    changes: Option<&'a ChangedSet>,
    stage: Stage,
    /// The Git renames composed across the compared history.
    renames: BTreeMap<String, String>,
}

/// What a receipt proves about the selected transaction.
struct Proof {
    /// The receipt is exactly the staged commit transaction.
    staged: bool,
    failure: Option<String>,
}

impl Gate<'_> {
    /// A malformed receipt, or a current one that does not prove the staged
    /// transaction, is a violation.
    fn proof<R: Receipt>(&self, receipt: &crate::Result<Option<R>>) -> Proof {
        let receipt = match receipt {
            Ok(Some(receipt)) => receipt,
            Ok(None) => {
                return Proof {
                    staged: false,
                    failure: None,
                };
            }
            Err(error) => {
                return Proof {
                    staged: false,
                    failure: Some(error.to_string()),
                };
            }
        };
        let staged = self.stage == Stage::Commit
            && self
                .changes
                .is_some_and(|changes| receipt.allows_transaction(self.git, &changes.entries));
        Proof {
            staged,
            failure: (!staged && receipt.planned_from_head(self.git)).then(|| {
                format!(
                    "{} receipt does not prove the complete staged transaction",
                    R::NAME
                )
            }),
        }
    }

    /// Accept a proven source rename or an exact portable-link migration.
    fn allows(&self, entry: &ChangedEntry) -> bool {
        receipt::source_history_allows(self.git, &self.renames, entry)
            || (entry.status == ChangeStatus::Modified && self.is_portable_link_migration(entry))
    }

    fn is_portable_link_migration(&self, entry: &ChangedEntry) -> bool {
        let Some(old_ref) = &entry.old_ref else {
            return false;
        };
        let old = self
            .git
            .text(&Revision::Commit(old_ref.clone()), &entry.path);
        let new = self.git.text(&entry.new, &entry.path);
        matches!((old, new), (Ok(old), Ok(new)) if is_portable_link_migration(&old, &new))
    }

    /// A CI comparison can contain a deletion for a target path that did not
    /// exist at the branch/target merge base: that is the same-path allocation
    /// race, not an edit of a published ADR. Anything present at that base
    /// stays immutable.
    fn is_branch_local_ci_change(&self, entry: &ChangedEntry) -> bool {
        let Some(target) = entry.old_ref.as_deref() else {
            return false;
        };
        let path = entry.previous_path.as_deref().unwrap_or(&entry.path);
        self.git.merge_base(target, "HEAD").is_ok_and(|merge_base| {
            matches!(self.git.file(&Revision::Commit(merge_base), path), Ok(None))
        })
    }

    /// When `old_ref` held a legacy `vault.adr` configuration, verify the
    /// transaction against `criv migrate`'s exact deterministic output.
    fn verify_migration(&self, current: &Config) -> Option<VerifiedMigration> {
        let changes = self.changes?;
        let old_ref = changes.old_ref.as_deref()?;
        match migrate::verify_git_migration(self.git, old_ref, current, changes) {
            Ok(Some(verified)) => Some(verified),
            Ok(None) | Err(_) => None,
        }
    }

    /// Reject a decision edit that also moves the configured decision
    /// directory, because the gate reads the new scope.
    fn scope_violation(&self, current: &Config) -> Option<String> {
        let changes = self.changes?;
        let paths = || {
            changes
                .entries
                .iter()
                .flat_map(|entry| [Some(entry.path.as_str()), entry.previous_path.as_deref()])
                .flatten()
        };
        if !paths().any(|path| path == CONFIG_FILE) {
            return None;
        }
        // An unborn `HEAD` or a configuration added by this change has no
        // earlier scope. One that cannot be read has an unknown scope.
        let old_ref = changes.old_ref.clone()?;
        let previous = match Config::at_revision(self.git, &Revision::Commit(old_ref.clone())) {
            Ok(None) => return None,
            Ok(Some(previous)) => previous,
            Err(error) => {
                return paths().any(|path| current.is_decision_path(path)).then(|| {
                    format!(
                        "{CONFIG_FILE} at `{old_ref}` cannot be read, so the decision scope it moves from is unknown in the same transaction as a decision change: {error}"
                    )
                });
            }
        };
        if previous.same_decision_scope(current) {
            return None;
        }
        paths()
            .any(|path| previous.is_decision_path(path) || current.is_decision_path(path))
            .then(|| {
                format!(
                    "{CONFIG_FILE} moves the decision scope from `{}/{}` to `{}/{}` in the same transaction as a decision change; the immutability gate would read the new scope",
                    previous.docs_dir(), previous.decisions_dir(), current.docs_dir(), current.decisions_dir()
                )
            })
    }
}

/// Report protected decision edits in Git entry order, after testing allowed
/// exceptions.
fn immutability_violations(
    config: &Config,
    changes: Option<&ChangedSet>,
    mut is_allowed: impl FnMut(&ChangedEntry) -> bool,
) -> Vec<String> {
    let Some(changes) = changes else {
        return Vec::new();
    };
    changes
        .entries
        .iter()
        .filter(|entry| !matches!(entry.status, ChangeStatus::Added | ChangeStatus::Copied))
        .filter(|entry| {
            config.is_decision_path(entry.previous_path.as_deref().unwrap_or(&entry.path))
        })
        .filter(|entry| !is_allowed(entry))
        .map(|entry| {
            let display_path = entry.previous_path.as_ref().map_or_else(
                || entry.path.clone(),
                |previous| format!("{previous} -> {}", entry.path),
            );
            format!(
                "{display_path}: decision files are immutable; add a new decision with `supersedes` instead of modifying an existing one"
            )
        })
        .collect()
}

fn is_portable_link_migration(old: &str, new: &str) -> bool {
    old != new && normalize_portable_decision_links(new) == old
}

/// Restore short decision aliases while preserving all text outside matching
/// links.
fn normalize_portable_decision_links(text: &str) -> String {
    let mut normalized = String::with_capacity(text.len());
    let mut start = 0;
    for span in markdown::wiki_link_spans(text) {
        let (Some(prefix), Some(body), Some(link)) = (
            text.get(start..span.outer.start),
            text.get(span.body),
            text.get(span.outer.clone()),
        ) else {
            break;
        };
        normalized.push_str(prefix);
        if let Some(alias) = portable_decision_link_alias(body) {
            normalized.push_str("[[");
            normalized.push_str(alias);
            normalized.push_str("]]");
        } else {
            normalized.push_str(link);
        }
        start = span.outer.end;
    }
    normalized.push_str(text.get(start..).unwrap_or_default());
    normalized
}

/// Return the decision alias only when its ID and fragment match the target.
fn portable_decision_link_alias(body: &str) -> Option<&str> {
    let (target, alias) = markdown::split_alias(body);
    let alias = alias?.trim();
    let (alias_base, alias_fragment) = markdown::split_fragment(alias);
    let id = DecisionId::parse(alias_base)?;
    let (target_base, target_fragment) = markdown::split_fragment(target);
    (target_fragment == alias_fragment && DecisionId::of_path(target_base.trim()) == Some(id))
        .then_some(alias)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::*;
    use crate::git::Comparison;
    use crate::git::fixture::git;

    fn changes(entries: Vec<ChangedEntry>) -> ChangedSet {
        ChangedSet {
            entries,
            old_ref: Some("HEAD".into()),
            new: None,
            basis: "test".into(),
        }
    }

    fn entry(status: ChangeStatus, path: &str, previous_path: Option<&str>) -> ChangedEntry {
        ChangedEntry {
            status,
            path: path.into(),
            previous_path: previous_path.map(Into::into),
            old_ref: Some("HEAD".into()),
            new: Revision::Worktree,
        }
    }

    /// A committed decision fixture so receipt checks compare real Git trees.
    fn decision_repository() -> tempfile::TempDir {
        let root = tempfile::TempDir::new().unwrap();
        git(root.path(), &["init", "-b", "main"]);
        fs::create_dir_all(root.path().join("docs/decisions")).unwrap();
        fs::write(
            root.path().join("criv.toml"),
            "[vault]\ndocs = \"docs\"\ndecisions = \"decisions\"\n",
        )
        .unwrap();
        fs::write(
            root.path().join("docs/decisions/20261117-base.md"),
            "Base decision\n",
        )
        .unwrap();
        git(root.path(), &["add", "."]);
        git(root.path(), &["commit", "-m", "base"]);
        root
    }

    fn gate_violations(
        files: &RepositoryFiles,
        config: &Config,
        changes: Option<&ChangedSet>,
        stage: Stage,
    ) -> Vec<String> {
        let git = GitRepository::discover(files.root()).unwrap();
        change_violations(files, git.as_ref(), config, changes, stage)
    }

    fn worktree_changes(root: &Path) -> ChangedSet {
        GitRepository::open(root)
            .unwrap()
            .changed_set(
                &Comparison::Worktree { old_ref: "HEAD" },
                &["docs/decisions", "criv.toml"],
            )
            .unwrap()
    }

    #[test]
    fn current_receipt_failures_follow_file_order_and_precede_scope_failure() {
        let root = decision_repository();
        let files = RepositoryFiles::open(root.path()).unwrap();
        let head = git(root.path(), &["rev-parse", "HEAD"]);
        fs::create_dir_all(root.path().join(".criv")).unwrap();
        let receipt = serde_json::json!({
            "schema": SourceReceipt::SCHEMA, "base_ref": "missing", "target_sha": head,
            "head_sha": head, "merge_base": head, "mappings": [], "files": []
        });
        fs::write(root.path().join(SourceReceipt::PATH), receipt.to_string()).unwrap();
        fs::write(
            root.path().join("docs/decisions/20261117-base.md"),
            "Edited\n",
        )
        .unwrap();
        fs::write(root.path().join("criv.toml"), "# Changed scope\n").unwrap();
        let mut changes = worktree_changes(root.path());
        changes.entries.push(entry(
            ChangeStatus::Modified,
            "other/decisions/20261117-existing.md",
            None,
        ));
        let config = Config::parse(Some("[vault]\ndocs = \"other\"\n")).unwrap();
        for stage in [Stage::Commit, Stage::Push] {
            let violations = gate_violations(&files, &config, Some(&changes), stage);
            assert_eq!(violations.len(), 3);
            assert!(violations[0].starts_with("other/decisions/20261117-existing.md:"));
            assert_eq!(
                violations[1],
                "source reconciliation receipt does not prove the complete staged transaction"
            );
            assert!(violations[2].starts_with("criv.toml moves the decision scope"));
        }
        assert_eq!(
            gate_violations(&files, &config, None, Stage::Commit).len(),
            1
        );
        git(root.path(), &["add", "."]);
        git(root.path(), &["commit", "-m", "advance beyond receipts"]);
        assert!(gate_violations(&files, &config, None, Stage::Commit).is_empty());
    }

    #[test]
    /// A malformed receipt proves nothing and is itself a violation.
    fn a_malformed_receipt_is_reported_and_proves_no_change() {
        let root = decision_repository();
        let files = RepositoryFiles::open(root.path()).unwrap();
        fs::create_dir_all(root.path().join(".criv")).unwrap();
        fs::write(root.path().join(SourceReceipt::PATH), "invalid receipt").unwrap();
        let malformed = "source reconciliation receipt is malformed; remove it only after recovering the worktree";
        for stage in [Stage::Commit, Stage::Push, Stage::Ci] {
            assert_eq!(
                gate_violations(&files, &Config::default(), None, stage),
                [malformed]
            );
        }
        fs::write(
            root.path().join("docs/decisions/20261117-base.md"),
            "Changed decision\n",
        )
        .unwrap();
        let changes = worktree_changes(root.path());
        let violations = gate_violations(&files, &Config::default(), Some(&changes), Stage::Commit);
        assert!(violations[0].starts_with("docs/decisions/20261117-base.md:"));
        assert_eq!(violations[1..], [malformed]);
    }

    #[test]
    fn an_unreadable_previous_configuration_blocks_a_decision_change() {
        let root = decision_repository();
        let files = RepositoryFiles::open(root.path()).unwrap();
        fs::write(root.path().join("criv.toml"), "[patterns.old]\n").unwrap();
        git(
            root.path(),
            &["commit", "-qam", "unsupported configuration"],
        );
        fs::write(root.path().join("criv.toml"), "").unwrap();
        fs::write(root.path().join("docs/decisions/20261117-new.md"), "New\n").unwrap();
        git(root.path(), &["add", "."]);
        let violations = gate_violations(
            &files,
            &Config::default(),
            Some(&worktree_changes(root.path())),
            Stage::Commit,
        );
        assert_eq!(violations.len(), 1);
        assert!(
            violations[0].starts_with("criv.toml at `HEAD` cannot be read"),
            "{violations:?}"
        );
    }

    #[test]
    fn scope_change_is_rejected_even_when_new_scope_hides_the_decision() {
        let root = decision_repository();
        let files = RepositoryFiles::open(root.path()).unwrap();
        fs::write(root.path().join("criv.toml"), "[vault]\ndocs = \"other\"\n").unwrap();
        fs::write(
            root.path().join("docs/decisions/20261117-base.md"),
            "Changed decision\n",
        )
        .unwrap();
        let current = Config::parse(Some("[vault]\ndocs = \"other\"\n")).unwrap();
        let violations = gate_violations(
            &files,
            &current,
            Some(&worktree_changes(root.path())),
            Stage::Commit,
        );
        assert_eq!(
            violations,
            [
                "criv.toml moves the decision scope from `docs/decisions` to `other/decisions` in the same transaction as a decision change; the immutability gate would read the new scope"
            ]
        );
    }

    #[test]
    fn ci_allows_branch_local_deletion_but_rejects_a_published_edit() {
        let root = decision_repository();
        let files = RepositoryFiles::open(root.path()).unwrap();
        git(root.path(), &["checkout", "-b", "target"]);
        fs::write(
            root.path().join("docs/decisions/20261117-target.md"),
            "Target decision\n",
        )
        .unwrap();
        git(root.path(), &["add", "."]);
        git(root.path(), &["commit", "-m", "target decision"]);
        git(root.path(), &["checkout", "main"]);
        fs::write(
            root.path().join("docs/decisions/20261117-base.md"),
            "Changed decision\n",
        )
        .unwrap();
        git(root.path(), &["add", "."]);
        git(root.path(), &["commit", "-m", "edit published decision"]);
        let changes = GitRepository::open(root.path())
            .unwrap()
            .changed_set(
                &Comparison::Trees {
                    old_ref: "target",
                    new_ref: "HEAD",
                },
                &[],
            )
            .unwrap();
        let violations = gate_violations(&files, &Config::default(), Some(&changes), Stage::Ci);
        assert_eq!(violations.len(), 1);
        assert!(violations[0].starts_with("docs/decisions/20261117-base.md:"));
        assert_eq!(
            gate_violations(&files, &Config::default(), Some(&changes), Stage::Push).len(),
            2
        );
    }

    #[test]
    fn immutability_allows_new_decisions_but_blocks_existing_changes() {
        let root = tempfile::TempDir::new().unwrap();
        let files = RepositoryFiles::open(root.path()).unwrap();
        let changes = changes(vec![
            entry(ChangeStatus::Added, "docs/decisions/20261117-new.md", None),
            entry(
                ChangeStatus::Modified,
                "docs/decisions/20261117-existing.md",
                None,
            ),
            entry(
                ChangeStatus::Renamed,
                "docs/decisions/20261117-renamed.md",
                Some("docs/decisions/20261117-old.md"),
            ),
            entry(ChangeStatus::Modified, "docs/decisions/README.md", None),
        ]);
        let violations = gate_violations(&files, &Config::default(), Some(&changes), Stage::Commit);

        assert_eq!(violations.len(), 2);
        assert!(violations[0].contains("20261117-existing"));
        assert!(violations[1].contains("20261117-old"));
    }

    #[test]
    fn legacy_migration_passes_exact_output_and_rejects_tampered_prose() {
        let root = tempfile::TempDir::new().unwrap();
        git(root.path(), &["init", "-b", "main"]);
        fs::create_dir_all(root.path().join("docs/adr")).unwrap();
        fs::write(
            root.path().join("criv.toml"),
            "[vault]\ndocs = \"docs\"\nadr = \"adr\"\n",
        )
        .unwrap();
        fs::write(
            root.path().join("docs/adr/0001-base.md"),
            "---\nid: ADR-0001\nkind: decision\ntitle: Base\nstatus: accepted\ndate: 2026-07-01\n---\n\n# Base\n\n## Context\n\nOriginal.\n\n## Decision\n\nKeep.\n\n## Consequences\n\nDone.\n",
        )
        .unwrap();
        git(root.path(), &["add", "."]);
        git(root.path(), &["commit", "-m", "legacy base"]);

        crate::migrate::run(root.path(), &crate::migrate::MigrateOptions::default()).unwrap();
        git(root.path(), &["add", "."]);
        let files = RepositoryFiles::open(root.path()).unwrap();
        let config = Config::load_from(&files).unwrap();
        let staged = GitRepository::open(root.path())
            .unwrap()
            .changed_set(&Comparison::Staged, &[])
            .unwrap();
        assert!(gate_violations(&files, &config, Some(&staged), Stage::Commit).is_empty());

        // Tampering with migrated prose must fail verification.
        let migrated = root.path().join("docs/decisions/20260701-base.md");
        let tampered = fs::read_to_string(&migrated)
            .unwrap()
            .replace("Original.", "Tampered.");
        fs::write(&migrated, tampered).unwrap();
        git(root.path(), &["add", "."]);
        let staged = GitRepository::open(root.path())
            .unwrap()
            .changed_set(&Comparison::Staged, &[])
            .unwrap();
        let violations = gate_violations(&files, &config, Some(&staged), Stage::Commit);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert!(violations[0].contains("does not match `criv migrate` output"));
    }

    #[test]
    fn working_tree_migration_requires_regular_readable_content() {
        let root = tempfile::TempDir::new().unwrap();
        git(root.path(), &["init"]);
        let path = "docs/decisions/20261117-test.md";
        fs::create_dir_all(root.path().join("docs/decisions")).unwrap();
        fs::write(root.path().join(path), "See [[DEC-20261117-example]].\n").unwrap();
        git(root.path(), &["add", "."]);
        git(root.path(), &["commit", "-m", "add decision"]);
        let files = RepositoryFiles::open(root.path()).unwrap();
        let changes = changes(vec![entry(ChangeStatus::Modified, path, None)]);
        let permitted = || {
            gate_violations(&files, &Config::default(), Some(&changes), Stage::Commit).is_empty()
        };
        let migrated = "See [[20261117-example|DEC-20261117-example]].\n";
        fs::write(root.path().join(path), migrated).unwrap();
        assert!(permitted());
        fs::remove_file(root.path().join(path)).unwrap();
        assert!(!permitted());
        #[cfg(unix)]
        {
            let external = tempfile::NamedTempFile::new().unwrap();
            fs::write(external.path(), migrated).unwrap();
            std::os::unix::fs::symlink(external.path(), root.path().join(path)).unwrap();
            assert!(!permitted());
        }
    }

    #[test]
    fn working_tree_migration_is_compared_as_git_would_stage_it() {
        let root = tempfile::TempDir::new().unwrap();
        git(root.path(), &["init"]);
        git(root.path(), &["config", "core.autocrlf", "true"]);
        let path = "docs/decisions/20261117-test.md";
        fs::create_dir_all(root.path().join("docs/decisions")).unwrap();
        fs::write(root.path().join(path), "See [[DEC-20261117-example]].\n").unwrap();
        git(root.path(), &["add", "."]);
        git(root.path(), &["commit", "-m", "add decision"]);
        fs::write(
            root.path().join(path),
            "See [[20261117-example|DEC-20261117-example]].\r\n",
        )
        .unwrap();
        let files = RepositoryFiles::open(root.path()).unwrap();
        let changes = changes(vec![entry(ChangeStatus::Modified, path, None)]);

        assert!(
            gate_violations(&files, &Config::default(), Some(&changes), Stage::Commit).is_empty()
        );
    }

    #[test]
    /// Accept equivalent decision links with matching targets and fragments.
    fn portable_link_migrations_are_allowed() {
        let old = "See [[DEC-20261117-use-dated-ids#Decision]].\n";
        let migrated = |target: &str| {
            is_portable_link_migration(
                old,
                &format!("See [[{target}#Decision|DEC-20261117-use-dated-ids#Decision]].\n"),
            )
        };

        assert!(migrated("20261117-use-dated-ids"));
        assert!(migrated("docs/decisions/20261117-use-dated-ids.md"));
        assert!(!migrated("20261117-other-decision"));
        assert!(!migrated("20261118-use-dated-ids"));
    }

    #[test]
    fn portable_link_migrations_reject_content_edits() {
        let old = "See [[DEC-20261117-example]].\n";
        let new = "Changed decision text and see [[20261117-example|DEC-20261117-example]].\n";

        assert!(!is_portable_link_migration(old, new));
    }

    #[test]
    fn portable_link_migrations_reject_mismatched_targets() {
        let old = "See [[DEC-20261117-example]].\n";
        let new = "See [[20261117-other|DEC-20261117-example]].\n";

        assert!(!is_portable_link_migration(old, new));
    }
}
