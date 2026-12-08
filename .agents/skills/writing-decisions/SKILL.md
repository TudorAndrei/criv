---
name: writing-decisions
description: Use when creating or superseding a criv decision record under docs/decisions, setting its governs scopes, or adding an inline policy pattern.
metadata:
  criv-template: blake3:3fee717749efcb12
---

# Writing decisions

criv stores generic decision records — architectural, product, tooling,
release, process, or operational — in one flat decision model. Use `tags:` in
frontmatter when a repository wants to group decisions by topic.

A decision note lives under `docs/decisions/` as `YYYYMMDD-slug.md` and carries
`id`, `kind: decision`, `title`, `status`, and `date`. Use one H1 matching
`title`, then H2 `Context`, `Decision`, and `Consequences` sections, once each
and in that order. Active decisions and drafts must meet this format; accepted
historical records keep their original bytes when superseded.

Start every new decision with `criv decision new "<title>"`. It writes the draft
`docs/decisions/YYYYMMDD-slug.md` and prints its path. The ID is
`DEC-YYYYMMDD-slug`: the UTC date of today and the slug of the title. The file
name is the ID without `DEC-`, and the `id` field is the ID. The draft has
`status: draft`, the date, the H1, and empty `Context`, `Decision`, and
`Consequences` sections. Fill in the three sections, add `governs:` if the
decision governs source files, and set `status` when the decision is ready. The
command fails, and writes nothing, when that ID already exists; choose a more
specific title. Never write the ID or the file name by hand.

## Governed scope

`governs:` lists the path globs and source selectors the decision controls.
Omitting `governs:` means the decision governs no source files — leave it out
for product, process, triage, or operational decisions that have no code scope.
Each glob in `governs:` must match at least one indexed source file; `criv check`
reports an unmatched glob as `unresolved-governs`. Name the files a reader would
open, and let the decision govern only what it really decides.

## Policy patterns

State an enforceable structural rule as an inline `policy.patterns` entry, so
the rule and its rationale stay in one file. Any active decision with
`policy.patterns` must declare a non-empty `governs:` scope (use
`governs: ["**"]` for a repository-wide policy); omitting `governs:` fails
validation with `missing-policy-governs`:

```yaml
governs:
  - src/**/*.rs
policy:
  patterns:
    - id: no-println
      language: rust
      pattern: "println!($$$ARGS)"
      message: Prefer structured diagnostics.
```

Use `pattern` for a simple ast-grep pattern and `rule` for full ast-grep YAML.
A decision's `policy.patterns` frontmatter is the only home for a persistent
named rule, addressed as `<DEC-ID>/local-id`, for example
`DEC-20261117-cache-compiled-policies/no-println`.

Inspect policy diagnostics before accepting the decision:

- `criv check --filter <DEC-ID>` — text diagnostics for one decision, each with
  its `fix:` line.
- `criv check --format json --filter <DEC-ID>` — the same diagnostics with
  `code` and `fix` as fields.
- `criv enforce --stage ci` — the complete policy gate. Add `--format json` for
  the counts, the violations, and the failure code.

## Immutability

An accepted decision is a historical record. Change a decision by writing a new
decision whose `supersedes:` names the old one, and leave the old file exactly
as it is.

The decision is complete when its globs resolve, its patterns match what the
message describes, and the vault is green.
