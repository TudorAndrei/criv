---
id: DEC-20261208-transform-criv-from-adr-to-generic-decision-records
kind: decision
title: Transform criv from ADR to generic decision records
status: accepted
date: 2026-12-08
supersedes:
  - DEC-20260823-confine-repository-reads
  - DEC-20261031-remove-likec4-from-criv
  - DEC-20261115-limit-document-processing-to-the-decision-folder
  - DEC-20261117-date-and-slug-decision-identifiers
governs:
  - src/check.rs
  - src/check/document.rs
  - src/config.rs
  - src/decision.rs
  - src/decision/create.rs
  - src/decision/gate.rs
  - src/decision/governs.rs
  - src/decision/receipt.rs
  - src/decision/reconcile_transaction.rs
  - src/decision/source_reconcile.rs
  - src/diagnostic.rs
  - src/discovery/**/*.rs
  - src/enforce.rs
  - src/identity.rs
  - src/init.rs
  - src/init/templates.rs
  - src/install.rs
  - src/install/**/*.rs
  - src/lib.rs
  - src/migrate.rs
  - src/policy_scan.rs
  - src/query.rs
  - src/repository.rs
  - src/source.rs
  - src/source/catalog.rs
  - src/source/graph.rs
  - src/source/paths.rs
  - src/state.rs
  - src/state/**/*.rs
  - src/structural.rs
  - src/vault.rs
  - src/watch.rs
  - crates/criv-state-wire/src/**/*.rs
  - crates/criv-wasm/src/**/*.rs
  - packages/criv-editor-state/src/**/*.ts
  - extensions/vscode-criv/src/**/*.ts
  - .obsidian/plugins/criv/src/**/*.ts
  - assets/skills/**/SKILL.md
  - package.json
policy:
  patterns:
    - id: no-caller-owned-reconciliation-snapshot
      language: rust
      rule: |
        any:
          - pattern: struct TransactionSnapshot { $$$FIELDS }
          - pattern: struct PathSnapshot { $$$FIELDS }
      message: Reconciliation callers must use the shared Snapshot owner in src/decision/reconcile_transaction.rs.
    - id: no-private-decision-child-import
      language: rust
      rule: |
        kind: scoped_identifier
        regex: '^crate::decision::(create|gate|receipt|governs|source_reconcile|reconcile_transaction)(::|$)'
      message: Callers must use the src/decision.rs interface, not a private decision child.
    - id: no-private-install-child-import
      language: rust
      rule: |
        kind: scoped_identifier
        regex: '^crate::install::(editor|skills)(::|$)'
      message: Callers must use the src/install.rs interface, not a private installation child.
    - id: no-private-repository-child-import
      language: rust
      rule: |
        kind: scoped_identifier
        regex: '^crate::repository::filesystem(::|$)'
      message: Callers must use the src/repository.rs interface, not its private filesystem child.
    - id: confined-repository-access-only
      language: rust
      rule: |
        all:
          - any:
              - pattern: std::fs::write($$$ARGS)
              - pattern: fs::write($$$ARGS)
              - pattern: std::fs::rename($$$ARGS)
              - pattern: fs::rename($$$ARGS)
              - pattern: std::fs::remove_file($$$ARGS)
              - pattern: fs::remove_file($$$ARGS)
              - pattern: std::fs::remove_dir_all($$$ARGS)
              - pattern: fs::remove_dir_all($$$ARGS)
              - pattern: std::fs::create_dir_all($$$ARGS)
              - pattern: fs::create_dir_all($$$ARGS)
              - pattern: File::create($$$ARGS)
              - pattern: std::fs::read_to_string($$$ARGS)
              - pattern: fs::read_to_string($$$ARGS)
              - pattern: std::fs::read($$$ARGS)
              - pattern: fs::read($$$ARGS)
              - pattern: std::fs::symlink_metadata($$$ARGS)
              - pattern: File::open($$$ARGS)
              - pattern: OpenOptions::new()
          - not:
              inside:
                pattern: |
                  mod tests { $$$ }
                stopBy: end
      message: Governed runtime code reads and writes repository files through RepositoryFiles; ambient file access is test-only.
    - id: no-native-linter-subprocess
      language: rust
      rule: |
        any:
          - pattern: Command::new("ruff")
          - pattern: Command::new("oxlint")
          - pattern: Command::new("eslint")
      message: Native language linters stay outside criv enforce and the runtime.
    - id: no-architecture-runtime-subprocess
      language: rust
      rule: |
        any:
          - pattern: Command::new("node")
          - pattern: Command::new("npx")
          - pattern: Command::new("likec4")
      message: criv has no architecture compiler runtime; decision validation and enforcement are independent.
    - id: no-removed-command-modules
      language: rust
      rule: |
        any:
          - pattern: mod search;
          - pattern: mod measurement;
      message: Core measurement and the standalone search command remain removed.
    - id: no-obsolete-init-flags
      language: rust
      rule: |
        any:
          - pattern: '"no-obsidian"'
          - pattern: '"no-vscode"'
          - pattern: '"no-hooks"'
          - pattern: '"force-hooks"'
      message: Hook and editor installation remain separate from criv init.
    - id: git2-only-through-git-boundary
      language: rust
      rule: |
        kind: scoped_identifier
        regex: '^git2::'
      message: git2 stays behind src/git.rs and exposes criv-owned values at caller boundaries.
    - id: no-state-pattern-fallback
      language: typescript
      rule: |
        any:
          - pattern: Object.keys($OBJ.patterns ?? {})
          - pattern: Object.keys($OBJ?.patterns ?? {})
      message: Registered patterns come from validated State, not from match keys.
    - id: no-editor-state-schema-literal
      language: typescript
      pattern: '"criv.state.v1"'
      message: State schema validation stays in the Rust-Wasm boundary.
    - id: no-editor-source-lookup-index
      language: typescript
      rule: |
        kind: identifier
        regex: '^(buildSourceTargetIndex|resolveSourceEntry|canonicalByLegacy)$'
      message: The canonical Wasm revision owns source-target lookup and legacy alias resolution.
    - id: no-host-pattern-projection-builder
      language: typescript
      pattern: function registeredPatterns($$$ARGS) { $$$BODY }
      message: Wasm supplies registered patterns as a prepared editor projection.
---

# Transform criv from ADR to generic decision records

## Context

criv was designed around Architecture Decision Records (ADRs): `docs/adr/`,
`vault.adr`, `ADR-*` identifiers, `criv adr ...`, and `adr-*` diagnostics. In
practice, teams — including criv's own repository — also recorded product,
tooling, release, CI, triage, and process decisions as ADRs because there was no
neutral decision record abstraction. Calling non-architectural decisions "ADRs"
overloads the term and misrepresents what the vault stores.

In addition, omitting `governs:` implicitly defaulted to `**`, causing a
non-code decision (such as an audit triage record) to claim governance over
every source file in the repository and skew `criv query coverage` and
`criv query governing`.

## Decision

Transform criv from an ADR-only tool into a flat, generic decision record tool,
making a clean breaking change accompanied by a deterministic migration command:

- **Flat generic Decision Record model**: Keep a single `kind: decision` model,
  one identifier format, and one decision directory without built-in decision
  subtypes or taxonomies. Repositories may use tags or freeform metadata to
  classify decisions if desired. Active decisions keep the required H1 matching
  `title` and the three H2 sections `Context`, `Decision`, and `Consequences`
  in order.
- **Clean-break identity (`DEC-YYYYMMDD-<slug>`)**: Every decision has the id
  `DEC-YYYYMMDD-<slug>` in `<decisions dir>/YYYYMMDD-<slug>.md`, policy pattern
  references `<DEC-ID>/local-id`, and index id `DEC-README`. Drop support for
  legacy `ADR-NNNN` and `ADR-YYYYMMDD-<slug>` IDs and drop the `legacy-adr-id`
  enforcement check.
- **CLI, configuration, and diagnostics**: Replace `criv adr` with
  `criv decision` (`criv decision new`, `criv decision reconcile-sources`),
  replace `criv query coverage --by adr` with `--by decision`, and replace
  `vault.adr` with `vault.decisions` (default `"decisions"`, giving
  `docs/decisions`). Refuse `vault.adr` in `criv.toml` with a message pointing
  to `vault.decisions` and `criv migrate`. Rename `adr-*` and `invalid-adr-id`
  diagnostic codes to `decision-*` and `invalid-decision-id`, and move the Rust
  module from `src/adr` to `src/decision`.
- **Explicit governance (`governs:`)**: Omitting `governs:` means the decision
  governs no source files, allowing product, process, and operational decisions
  to coexist cleanly without polluting code coverage. Any active decision that
  declares `policy.patterns` must declare a non-empty `governs:` scope (use
  `governs: ["**"]` for repository-wide policies); missing `governs:` on a
  policy-bearing decision fails validation with `missing-policy-governs`.
- **Deterministic migration (`criv migrate`) and enforcement verification**:
  Add `criv migrate [--check]` in `src/migrate.rs`. Given a legacy `criv.toml`
  with `vault.adr`, it deterministically rewrites `vault.adr` to
  `vault.decisions` (mapping `"adr"` to `"decisions"` and keeping custom folder
  names), moves and renames legacy `NNNN-slug.md` and `YYYYMMDD-slug.md`
  records to `YYYYMMDD-<title-slug>.md` using their frontmatter `date:`,
  rewrites `id`, `supersedes`, `superseded_by`, `targets.patterns`, `README.md`,
  and wiki-links (including `[[match:...]]`), adds explicit `governs: ["**"]`
  only to active policy-bearing decisions that lacked `governs:`, moves passive
  assets, and refreshes shipped agent skills when present. When `criv enforce`
  sees a transition from legacy `vault.adr` to `vault.decisions`, `src/decision/gate.rs`
  verifies the transaction against `criv migrate`'s exact deterministic output
  so commit, push, and CI stages pass without weakening immutability.
- **Retained architecture and policies**: Retain the decision-folder-only scope
  from
  [[20261115-limit-document-processing-to-the-decision-folder|DEC-20261115-limit-document-processing-to-the-decision-folder]],
  the repository read/write confinement from
  [[20260823-confine-repository-reads|DEC-20260823-confine-repository-reads]],
  the runtime and editor boundary policies from
  [[20261031-remove-likec4-from-criv|DEC-20261031-remove-likec4-from-criv]],
  and the decision module ownership from
  [[20261117-date-and-slug-decision-identifiers|DEC-20261117-date-and-slug-decision-identifiers]],
  updated for `src/decision.rs`, `src/decision/*`, and `src/migrate.rs`.

## Consequences

This is a breaking change that triggers a major version bump per
[[20261109-bump-the-major-version-for-every-breaking-change|DEC-20261109-bump-the-major-version-for-every-breaking-change]].
Existing ADR vaults fail fast on `vault.adr` until migrated with `criv migrate`.

All durable decisions — architectural, product, tooling, release, and process —
share one consistent vocabulary and folder without mislabeling non-architectural
choices as ADRs, and non-code decisions no longer falsely claim repository-wide
source governance.

This repository uses `criv migrate` to move its own 197 historical records
from `docs/adr/` to `docs/decisions/` under `DEC-YYYYMMDD-<slug>` identifiers.
