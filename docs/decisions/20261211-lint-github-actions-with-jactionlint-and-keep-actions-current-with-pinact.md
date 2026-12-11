---
id: DEC-20261211-lint-github-actions-with-jactionlint-and-keep-actions-current-with-pinact
kind: decision
title: Lint GitHub Actions with jactionlint and keep actions current with pinact
status: accepted
date: 2026-12-11
supersedes:
  - DEC-20260515-offline-zizmor-actions-security-check
  - DEC-20261122-cache-hosted-tools-without-a-compiler-cache
  - DEC-20261122-remove-the-performance-tooling
governs:
  - src/*.rs
  - src/state/snapshots.rs
  - src/init/templates.rs
  - src/source/graph.rs
  - Cargo.toml
  - Cargo.lock
  - crates/**/Cargo.toml
  - crates/criv-state-wire/src/lib.rs
  - crates/criv-wasm/src/lib.rs
  - crates/criv-wasm/src/source.rs
  - criv.toml
  - .gitignore
  - mise.toml
  - mise.lock
  - hk.pkl
  - package.json
  - package-lock.json
  - packages/**/package.json
  - packages/criv-editor-state/src/*.ts
  - .obsidian/plugins/criv/package.json
  - .obsidian/plugins/criv/src/**
  - extensions/vscode-criv/package.json
  - extensions/vscode-criv/src/**
  - extensions/vscode-criv/README.md
  - fixtures/editor/source-target-lookup.v1.json
  - .github/workflows/**
  - .github/actions/setup-build-tools/**
  - scripts/prepare-docs-site.mjs
  - scripts/release-auto.sh
  - tests/ci-cache.sh
  - tests/hosted_release_scripts.sh
  - .config/wt.toml
  - .worktreeinclude
policy:
  patterns:
    - id: no-repeated-reverse-query-scans
      language: rust
      rule: |
        any:
          - pattern: cited_by($VAULT, $ID)
          - pattern: orphan_docs($VAULT)
          - pattern: references($VAULT, $SYMBOL)
          - pattern: nodes($VAULT, $KIND, $WITHOUT_DOCS)
      message: Reverse queries must use the request-local NoteCitationIndex or SourceReferenceIndex instead of repeated vault scans.
targets:
  symbols:
    - src/query.rs#type:NoteCitationIndex
    - src/query.rs#type:SourceReferenceIndex
    - src/query.rs#type:QueryCommand/member:answer
    - src/query.rs#fn:collect_source_reference_keys
---

# Lint GitHub Actions with jactionlint and keep actions current with pinact

## Context

[[20260515-offline-zizmor-actions-security-check|DEC-20260515-offline-zizmor-actions-security-check]]
runs two tools on the workflows: actionlint for workflow correctness and
offline zizmor for security audits.

The pinned actionlint 1.7.12 does not parse GitHub's `$/` action references.
[[20261122-cache-hosted-tools-without-a-compiler-cache|DEC-20261122-cache-hosted-tools-without-a-compiler-cache]]
added `scripts/lint-workflows.sh` to rewrite those lines before actionlint
reads them.

jactionlint is a maintained actionlint fork. It runs the actionlint checks and
the zizmor-style security audits, offline, in one binary. It parses `$/`
references directly. hk ships it as `Builtins.jactionlint`, which also
reports its mechanical fixes as a patch.

Updating the pinned action SHAs was a manual step, and several actions were
one or more major versions behind.

## Decision

Lint workflows, composite actions, and Dependabot configuration with
jactionlint through `Builtins.jactionlint` in the shared hk steps. Pin it in
`mise.toml` with the `aqua:jdx/jactionlint` backend. Remove actionlint,
zizmor, and `scripts/lint-workflows.sh`.

Every job sets `timeout-minutes`, as the jactionlint default profile requires.
Each limit leaves several times the job's warm-cache duration, so a cold build
still fits.

Actions stay pinned to full commit SHAs with version comments. jactionlint
checks this offline. The `mise run update-actions` task runs
`pinact run --update --verify-comment` to move each pin to the newest release.
It needs GitHub API access, so it is not part of a hook.

These parts of the superseded decisions stay in force:

- Local hook checks do not need a GitHub token or network access.
- Everything in
  [[20261122-cache-hosted-tools-without-a-compiler-cache|DEC-20261122-cache-hosted-tools-without-a-compiler-cache]]
  except the actionlint rewrite. Workflows still use `$/` references to the
  shared setup action.
- Everything in
  [[20261122-remove-the-performance-tooling|DEC-20261122-remove-the-performance-tooling]].
  This decision holds its remaining `governs` scope, its targets, and its
  policy,
  [[match:DEC-20261211-lint-github-actions-with-jactionlint-and-keep-actions-current-with-pinact/no-repeated-reverse-query-scans]].

## Consequences

One tool replaces two, and no script rewrites the workflow files before they
are linted.

A job that hangs stops at its limit and does not use the default six hours.
A job that slows down past its limit must raise the limit.

Action upgrades are one task run, followed by a review of the release notes
for each major version change.
