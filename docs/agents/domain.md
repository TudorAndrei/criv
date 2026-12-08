---
id: agents-domain
kind: doc
title: Domain Docs For Agent Skills
---

# Domain Docs For Agent Skills

How the engineering skills should consume this repo's domain documentation when
exploring the codebase. This is a single-context repo.

## Before exploring, read these

- **`CONTEXT.md`** at the repo root, if it exists.
- **`docs/decisions/`** — read decision records that touch the area you are
  about to work in. They record durable decisions and rationale. There are too
  many to read linearly; use the queries below to find the ones that govern
  your files.
- **`tests/features/`** — executable Gherkin specifications for user-facing
  features and flows. Read [[testing]] when adding or migrating scenarios.
- **`AGENTS.md`** at the repo root — verification commands and repo conventions.

If `CONTEXT.md` doesn't exist, **proceed silently**. Don't flag its absence and
don't suggest creating it upfront. The `/domain-modeling` skill creates it lazily
when terms actually get resolved.

## File structure

```text
/
├── AGENTS.md
├── docs/
│   ├── decisions/          ← decisions, criv-governed
│   ├── agents/             ← this configuration
│   ├── architecture/       ← agent-authored LikeC4 workspace
│   └── query-reference.md
├── tests/features/         ← executable user-facing scenarios
└── src/
```

## Finding the right decision

`docs/decisions/` is large enough that reading it linearly is the wrong move.
Use criv:

```sh
criv query governing src/watch.rs                       # which decisions govern this file
criv query governs DEC-20260512-content-addressed-state # what a decision controls
rg -n -i "<topic>" docs/                                # search note text
```

## Remove inactive worktrees

Run `git worktree list` before and after work that uses a separate worktree.
Remove a clean worktree with `wt remove` as soon as its work is complete or the
worktree is no longer active. Do not keep a research worktree only as a branch
backup. Use `wt remove --no-delete-branch <branch>` when an unmerged branch must
remain available. Never remove a dirty worktree without first preserving its
changes.

## Decision conventions specific to this repo

- Accepted decisions are **immutable**. Never edit, delete, or rename one to
  change a decision. Write a new decision with `supersedes:` instead.
- Create a new decision with `criv decision new "<title>"`. It writes the draft
  `docs/decisions/YYYYMMDD-slug.md` with the id `DEC-YYYYMMDD-slug` and prints
  its path.
- Decisions may carry `governs:` path globs, and may carry inline
  `policy.patterns` ast-grep rules (which require non-empty `governs:`) that
  `criv check` and `criv enforce` evaluate.
- Records under `docs/decisions/` need frontmatter with `id`, `kind`, and
  `title`. General documents outside the decision folder are maintained
  separately.

## Use the project's vocabulary

When your output names a domain concept — an issue title, a refactor proposal, a
hypothesis, a test name — use the term the decisions already use. Don't drift to
synonyms.

If the concept you need isn't named anywhere yet, that's a signal: either you're
inventing language the project doesn't use (reconsider) or there's a real gap
(note it for `/domain-modeling`).

## Flag decision conflicts

If your output contradicts an existing decision, surface it explicitly rather
than silently overriding:

> _Contradicts `DEC-20260512-content-addressed-state-and-diffing` — but worth reopening because…_

Because accepted decisions are immutable here, "reopening" concretely means
writing a superseding decision, not amending the old one.
