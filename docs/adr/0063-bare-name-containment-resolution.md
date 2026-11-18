---
id: ADR-0063
title: "Bare names that name a plan's own output resolve to the plan"
status: accepted
date: 2026-11-18
scope: [cli, core/actions]
superseded_by: null
negative_knowledge: true
---

# 0063. Bare names that name a plan's own output resolve to the plan

- Status: Accepted (narrows the bare-name rule in [ADR-0034](0034-plan-output-namespaces-and-part-layout.md))
- Date: 2026-11-18
- Deciders: Core Engineering Team

---

## Context and Problem Statement

[ADR-0034](0034-plan-output-namespaces-and-part-layout.md) introduced the
universal target identifier and rejected every bare name that matched both a
plan and an output. That rule protected against real cross-plan shadowing: a
plan `a` may deploy an output `x` while an unrelated plan `x` exists, and the
bare name `x` cannot decide between `a:x` and plan `x:*`.

The rule also rejected a case that carries no such ambiguity. A plan may
deploy an output that shares the plan's own name:

```toml
name = "networkmanager"

[[output]]
name = "libnm"

[[output]]
name = "networkmanager"
```

`wright install networkmanager` resolves the argument against the plan index
and builds both outputs. `wright remove networkmanager` instead failed with
`ambiguous target`, because the same string also names one of that plan's
outputs. Users therefore had to discover `networkmanager:*` before they could
undo the install they had just performed — a direct asymmetry between the two
commands that operate on the same plan name.

The failure was made worse by the renderer: the disambiguation hint lived at
the end of a long headline that terminal-width truncation removed, while the
`help` row degraded to a log-path pointer. The user saw `(2 deployed
outputs...` and no next action.

## Decision Drivers

- **Install/remove symmetry.** A plan name accepted by `install` must address
  the same unit in every command that acts on deployed state.
- **The plan is the user's unit.** Outputs are an authoring decomposition; a
  bare name shared with one of the plan's own outputs still identifies
  exactly one plan.
- **Only cross-plan shadowing is undecidable.** The ADR-0034 hazard comes from
  two different plans competing for one bare name, not from one plan
  containing its own name.
- **No silent partial convergence.** Defaulting to the single output would
  leave sibling outputs deployed and contradict the plan unit the user asked
  for.
- **Guidance must survive rendering.** The next action belongs in a field the
  renderer never truncates.

## Considered Options

- **Option 1: Resolve same-plan containment to the plan; keep cross-plan
  collisions ambiguous.**
- **Option 2: Keep the strict ADR-0034 rule and fix only the error rendering.**
- **Option 3: Resolve same-plan containment to the single output.**
- **Option 4: Make the default depend on the command (`remove` plan-level,
  queries output-level).**

## Decision Outcome

Chosen option: **Option 1**.

`identify::resolve_bare` now distinguishes the two collisions:

- If the matched output belongs to the matched plan (`part.plan_id ==
  plan.id`) and the plan has **more than one** deployed output, the bare name
  resolves to `ResolvedTarget::Plan`, i.e. every deployed output.
  `plan:output` remains the way to address exactly one output.
- When the plan has exactly one deployed output, both projections address the
  same part, so resolution stays at `ResolvedTarget::Output`. This preserves
  the existing text and JSON shape (`part`/`files`) for single-output plans;
  only the previously rejected multi-output case changes.
- If the matched output belongs to a different plan, resolution still fails.
  The error is a structured `Diagnostic` with a short headline
  (`ambiguous target '<name>'`), the competing plan/output pair in a note, and
  both absolute forms in `help`:

  ```text
  error: ambiguous target 'x'
    matches plan 'x' (1 deployed output) and output 'x' of plan 'a'
    help      use 'x:*' for the whole plan or 'a:x' for just the output
  ```

The renderer's diagnostic contract is tightened alongside the rule:

- Dim key columns pad their text **before** applying ANSI, so escape bytes
  never consume the 10-column label width (`help      …`, never `helpsee …`).
- `location`, `expected`, `actual`, `log`, and `help` rows are exempt from
  width truncation. `help` carries the user's next action and must always
  survive.
- `wright list` accepts the same optional target, so a name can be inspected
  before it is acted on.

### Positive Consequences

- `wright install <plan>` and `wright remove <plan>` address the same set of
  outputs; the plan remains the primary unit across the CLI.
- Single-output plans keep their existing `Output` resolution, so
  `wright files zlib --json` and `wright check zlib` keep their current
  schemas and scope labels.
- A bare name that contains its own output no longer forces the user to learn
  `plan:*` to recover from an install.
- Cross-plan shadowing still fails loudly, with an unambiguous absolute form
  for each interpretation.
- Actionable guidance is structurally protected from terminal truncation and
  colour-related column collapse.

### Negative Consequences

- `wright remove <plan>` now removes a superset when the user meant only the
  same-named output. `plan:output` is the explicit escape hatch; the existing
  dependency blocker, `--recursive`/`--force` gates, and `--dry-run` bound the
  blast radius.
- `wright files <plan>`, `wright history <plan>`, and `wright check <plan>`
  likewise cover every output rather than the same-named one. This is the
  intended plan-level meaning, not a command-specific exception.

## Rejected Alternatives & Negative Knowledge

### Why Option 2 (strict rule, better rendering) Was Discarded

It preserves a grammar that makes `install` and `remove` disagree about what a
plan name means. The rendering fixes are still adopted, but they treat the
symptom rather than the false ambiguity.

### Why Option 3 (output-level default) Was Discarded

Removing `networkmanager` would leave `libnm` deployed while reporting
success, so the plan would be half-converged after an operation the user
described at plan granularity. It also inverts the `install` symmetry.

### Why Option 4 (command-specific defaults) Was Discarded

Two commands accepting the same string with different meanings makes the
identifier grammar dependent on context, breaks shell history reuse, and
requires every future target-taking command to pick a side.

### Why Forbidding the Name Overlap Was Not Revisited

ADR-0034 already rejected authoring-time bans: plan and output vocabularies
naturally overlap (`docs`, `networkmanager`), the deployed part namespace is
already globally unique, and a ban cannot repair existing installations. Lint
continues to warn about collisions.
