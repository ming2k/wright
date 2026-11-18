---
id: ADR-0062
title: "Install-route column in the resolution table"
status: accepted
date: 2026-11-18
scope: [core/model, core/actions, cli]
superseded_by: null
negative_knowledge: true
---

# 0062. Install-route column in the resolution table

- Status: Accepted (extends the Stage 1 row layout of [ADR-0061](0061-three-phase-pipeline-viewport-and-gutterless-diagnostics.md))
- Date: 2026-11-18
- Deciders: Core Engineering Team

---

## Context and Problem Statement

Before answering the confirmation prompt, `Resolving dependencies` reports the
plans that will change, their version transition, and why each one entered the
transaction. It does not report *how* each plan will be obtained. An operator
therefore cannot distinguish a plan that will be restored from an already-sealed
part in the content-addressed store from one that will be fetched, compiled, and
sealed from source until the `Executing` viewport starts — or at all on a
non-TTY, where the viewport is line-oriented and compressed.

The confirmation prompt is exactly where that distinction changes the decision.
A forty-plan transaction that is thirty-nine cache hits is a very different
commitment from one that compiles forty plans, and `--no-cache` / `--force`
silently convert every row to a source build.

## Decision Drivers

- **Route before consent:** the restore-versus-build decision must be visible
  before the operator answers `Proceed with N plans?`, not discovered afterwards.
- **One predicate:** the displayed route must be the same predicate the
  executor uses to skip the forge, so the preview cannot promise a restore that
  execution does not perform.
- **Preserve the causal reading:** the existing `<plan> <version> <reason>`
  grammar and DFS causal chains must remain the dominant narrative, and the
  layout must stay within the width-safe single-line contract ([ADR-0059](0059-width-safe-single-line-terminal-output.md)).
- **Stay static:** the resolution phase reports a prediction, not live progress;
  live `fetch -> build -> seal -> deploy` state remains exclusively owned by
  `Executing` ([ADR-0061](0061-three-phase-pipeline-viewport-and-gutterless-diagnostics.md)).

## Considered Options

- **Option 1: Add a fourth `route` column to Stage 1 rows.** Render
  `<plan>  <version>  <route>  <reason>` with `route` being `cached` or `source`.
- **Option 2: Merge the predicted pipeline chain into Stage 1.** Render
  `restore -> deploy` or `fetch -> build -> seal -> deploy` in the resolution
  table. This is the unified-table option already rejected by ADR-0061.
- **Option 3: Annotate only the confirmation prompt.** Append aggregate counts
  such as `(39 cached, 1 source)` to the `Proceed with N plans?` line.
- **Option 4: Keep the route out of the preview.** Rely on the `Executing`
  viewport to reveal it once the transaction starts.

## Decision Outcome

Chosen option: **Option 1**, because it answers the question per plan without
repeating the pipeline grammar, without mutating lines above the prompt, and
without adding a second source of truth for the execution chain.

### Row Layout

Stage 1 rows become four left-aligned columns separated by two spaces:

```text
Resolving dependencies
  Targets
    networkmanager  1.58.1-2  cached
  Dependencies
    libnm           1.58.1-2  source  from networkmanager
```

- `route` is `cached` when every declared output part for the plan's closure
  fingerprint resolves in the CAS and matches its manifest, so the executor can
  run `restore -> deploy`.
- `route` is `source` otherwise, including volatile sources ([ADR-0054](0054-content-addressed-source-identity.md)),
  `--force`, and `--no-cache`. A source row will run
  `fetch -> build -> seal -> deploy`.
- `cached` is dim green; `source` is dim. The causal `reason` column stays dim.
- Empty `reason` cells (targets) end after `route`; they are not padded with
  trailing whitespace.

### Resolution Timing

- Closure fingerprints and the CAS lookups run before the `Resolving
  dependencies` table is rendered, so the prompt never waits on hidden work
  after the operator has answered.
- The pre-prompt fingerprints are reused by the execution phase instead of
  being recomputed.
- A cold build (`--no-cache`) cannot resolve fingerprints until after its purge
  ([ADR-0057](0057-transactional-cold-purge-and-trust-boundary.md)); it defers
  them, reports every plan as `source`, and resolves the real fingerprints after
  the purge.
- Execution rechecks CAS hits after crash recovery. The preview is a prediction;
  the per-batch restore check and the `Executing` viewport remain authoritative
  if recovery invalidates an entry between the prompt and the batch.

### Positive Consequences

- The operator can tell a warm transaction from a cold one at the confirmation
  prompt without running it.
- `--no-cache` and `--force` visibly report every plan as `source`, making the
  trust-boundary meaning of those flags explicit.
- The route column is short and fixed-width, so it cannot push the causal chain
  past the width-safe limit more than an extra seven columns.

### Negative Consequences

- The prompt is preceded by one closure-fingerprint pass and one CAS stat pass
  per plan; for very large build sets this delays the prompt by the cost of
  hashing local sources and probing the store.
- The displayed route can become stale if crash recovery removes a CAS entry
  between the prompt and execution. This is bounded: execution rechecks and the
  viewport never claims a restore it cannot perform.

## Rejected Alternatives & Negative Knowledge

### Why a prompt-level aggregate was rejected

`Proceed with 40 plans (39 cached, 1 source)? [Y/n]` answers the portfolio
question but not the per-plan question. It cannot tell the operator *which* plan
will compile for an hour, and it hides reverse-dependency rebuilds behind a
count.

### Why the predicted pipeline chain was rejected

Rendering `restore -> deploy` / `fetch -> build -> seal -> deploy` in Stage 1 is
the unified resolution-and-execution table rejected by ADR-0061 Option 3. It
duplicates the `Executing` grammar, consumes the horizontal budget needed for
causal chains, and invites the stage chain to drift between the two phases.

### Why deferring the route to `Executing` was rejected

By the time `Executing` renders, the operator has already consented. The
distinction between a restore and a compile is most valuable before consent, and
non-TTY output does not render the live viewport at all.
