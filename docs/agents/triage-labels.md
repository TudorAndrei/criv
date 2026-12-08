---
id: agents-triage-labels
kind: doc
title: Triage Labels For Agent Skills
---

# Triage Labels For Agent Skills

The skills speak in terms of five canonical triage roles. This file maps those
roles to the label strings used in this repo's GitHub Issues.

| Label in mattpocock/skills | Label in our tracker | Meaning                                  |
| -------------------------- | -------------------- | ---------------------------------------- |
| `needs-triage`             | `needs-triage`       | Maintainer needs to evaluate this issue  |
| `needs-info`               | `needs-info`         | Waiting on reporter for more information |
| `ready-for-agent`          | `ready-for-agent`    | Fully specified, ready for an AFK agent  |
| `ready-for-human`          | `ready-for-human`    | Requires human implementation            |
| `wontfix`                  | `wontfix`            | Will not be actioned                     |

When a skill mentions a role (e.g. "apply the AFK-ready triage label"), use the
corresponding label string from this table.

All five labels exist in the repository. Create none of them; `gh label create`
fails on a label that is already there.

## The rest of the taxonomy

Two more label families are in use, and a new issue should carry one from each.

| Family      | Labels                                                                                                                                                                                     |
| ----------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `priority:` | `priority:high`, `priority:medium`, `priority:low`, `priority:very-low`                                                                                                                    |
| `scope:`    | `scope:adr`, `scope:ci`, `scope:cli`, `scope:init`, `scope:obsidian`, `scope:performance`, `scope:policy`, `scope:source`, `scope:state`, `scope:testing`, `scope:tooling`, `scope:vscode` |

Read the live list with `gh label list` before applying one, because the
families grow.

## Terminal states are decisions

This repository records decisions under `docs/decisions/`, and the two terminal
triage outcomes are decisions.

**Closing as done.** When the work settled a question about how criv behaves —
what a command does, what it refuses to do, what a generated artifact looks like
— write a decision record before closing. Pure implementation of an
already-decided behavior does not need one; changing or establishing a behavior
does.

**Closing as `wontfix`.** A `wontfix` is a decision not to do something, and the
reasoning is worth more than the label. Write a decision record explaining what
was proposed and why it was rejected, then close with a link to it.

Both cases follow the normal decision workflow:

- `criv decision new "<title>"` to create the draft with its id and file name;
  never guess them.
- Required frontmatter is `id`, `kind: decision`, `title`, `status`, `date`.
- Use `governs:` for the path globs the decision controls (omit it when the
  decision governs no source files).
- Accepted decisions are immutable. To change a past decision, write a new
  decision with `supersedes:` pointing at the old one — never edit it.
- Run `criv check` before finishing.

An issue closed as done or `wontfix` should link the decision record that
settled it, so the reasoning survives the issue being closed.
