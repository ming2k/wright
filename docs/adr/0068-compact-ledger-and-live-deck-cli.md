---
id: ADR-0068
title: "Compact dual-axis CLI: flat preview, append-only ledger, and live deck"
status: accepted
date: 2026-12-11
scope: [core/model, core/resolve, core/actions, cli]
superseded_by: null
negative_knowledge: true
---

# 0068. Compact dual-axis CLI: flat preview, append-only ledger, and live deck

- Status: Accepted (supersedes [ADR-0061](0061-three-phase-pipeline-viewport-and-gutterless-diagnostics.md) and [ADR-0062](0062-install-route-column-in-resolution-table.md); replaces the legacy 12-column right-aligned action stream and single-line bar from [ADR-0021](0021-cargo-style-span-driven-output.md))
- Date: 2026-12-11
- Deciders: Core Engineering Team

---

## Context and Problem Statement

[ADR-0061](0061-three-phase-pipeline-viewport-and-gutterless-diagnostics.md) and [ADR-0062](0062-install-route-column-in-resolution-table.md) replaced the earlier Cargo-style stream with a three-phase wave-table viewport (`Resolving dependencies`, `Executing`, `Summary`). In real use, that architecture still suffered from five structural problems:

1. **Vertical and horizontal looseness.** Three indentation levels (`0 / 2 / 4`), hollow section headings (`Resolving dependencies`, `Targets`, `Executing`, `Wave 1`, `Summary`), hardcoded 12-column summary key padding, and global left-column plan-name alignment produced sparse, airy output. Installing a single plan consumed 8–10 lines for 2 lines of actual information.
2. **Wave-table viewport friction.** Rendering all pending waves in place repeated the entire plan list after confirmation, quickly overflowed terminal height into `... N more lines` truncation, leaked internal scheduler wave batching into the operator UI, and oscillated vertically as 1-line sub-stage drill-downs appeared and collapsed.
3. **Silent non-TTY / CI builds.** Because `PipelineViewport` deferred printing waves until settlement on non-TTY stderr, long source builds (e.g. `llvm`, `gcc`) produced no output until completion, risking CI hang timeouts.
4. **Opaque route and causal labels.** `cached` vs `source` was ambiguous between cached source tarballs and cached built parts, hid forge stage checkpoint resumption, and `from curl -> .. -> c-ares` inverted the direct relationship to the current row's plan.
5. **Dual-track output debt.** `install`/`upgrade`/`build` used ADR-0061 while `remove`/`doctor`/`clean`/`merge`/`check` retained ADR-0059's 12-column right-aligned Cargo verbs, `dry-run` printed plans twice, and `storage` wrote human-readable data tables to `stderr` instead of `stdout`.

## Decision Drivers

- **Two orthogonal axes:** Separate `stdout` (pure pipeable data) from `stderr` (process narrative and interaction), and separate permanent scrollback facts (**Append-Only Ledger**) from transient active workers (**Ephemeral Live Deck**).
- **Zero decoration, column-12 spine:** No box borders, no status icons, no fake proportional progress bars (`[=====>]`), no diagnostic gutters (`|`, `=`, `-->`), and strictly `0 / 2` indentation.
- **Self-explanatory preview without new jargon:** Show each plan's exact start-to-end execution range (`deploy`, `seal..deploy`, `compile..deploy`, `fetch..deploy`) using Wright's existing stage names, and state the direct dependency domain and parent (`build/link/runtime dep of <parent> (for <target>)`).
- **One unified grammar across all 21 commands:** Eliminate the legacy 12-column right-aligned Cargo renderer and the fallback progress bar completely.

## Considered Options

- **Option 1: Dual-axis compact architecture (flat 4-column preview + col-12 append-only ledger + height-capped ephemeral live deck).**
- **Option 2: Tighter variant of ADR-0061's wave-table viewport.**
- **Option 3: Full-screen alternate-screen TUI (`ratatui`).**

## Decision Outcome

Chosen option: **Option 1**, because it breaks clean with all dual-track legacy renderers, cuts vertical output height by 45–70%, keeps non-TTY/CI builds streaming in real time, eliminates height jitter and pending-wave overflow, and gives every command one cohesive visual grammar.

### 1. Channel Separation (`stdout` vs `stderr`)

- **`stdout` (Data):** Reserved exclusively for query data (`list`, `files`, `owner`, `history`, `storage`, `resolve`, `plan`, `graph`). Single-column outputs remain plain lines for piping; multi-column tables (`list -l`, `storage`, `history`) use dynamic compact left-aligned columns with 2-space gaps and no uppercase banner headers; `--json` remains machine-readable. `wright storage` moves its human-readable table from `stderr` to `stdout`.
- **`stderr` (Process & Interaction):** Carries transaction previews, confirmation prompts, append-only event records, the transient live deck, warnings, and diagnostics.

### 2. Column-12 Spine & Strict `0 / 2` Indentation (`stderr`)

Every `stderr` event record and diagnostic block shares a single vertical alignment axis at column 12:

- **Primary record (0-space indent):** `{verb:<10}  {body}` (10-column left-aligned lowercase verb + 2 spaces; body starts at column 12).
- **Attached key-value row (2-space indent):** `  {key:<8}  {value}` (`2 + 8 + 2 = 12`; value aligns at column 12; never truncated on TTY, wrapped with a 12-column hanging indent).
- **Attached free-text / log tail (2-space indent):** `  {line}` (pure spaces, no gutter, cleanly copy-pasteable).

Closed core verb set:
- **Live deck:** `fetch`, `build`, `seal`, `deploy`, `progress` (plus single-task domain verbs such as `image`).
- **Ledger outcomes:** `built`, `deployed`, `inhibited`, `removed`, `cleaned`, `checked`, `purged`, `done`, `dry-run`.
- **Diagnostics:** `warning`, `failed`, `error`.

### 3. Flat 4-Column Preview & Binary Confirmation

Transaction previews (`install`, `upgrade`, `remove`, `--dry-run`) drop all `Resolving dependencies` / `Targets` / `Dependencies` / `Dependents` headings and render flat 0-indent rows:

```text
curl     8.9.1 -> 8.10.0  deploy
ripgrep  14.1.1           fetch..deploy
openssl  3.3.1 -> 3.3.2   compile..deploy  link dep of curl
nghttp2  1.62.0           deploy           link dep of curl
zlib     1.3.1            seal..deploy     link dep of openssl (for curl)
perl     5.40.0           fetch..deploy    build dep of c-ares (for curl)
git      2.46.0           fetch..deploy    links curl
Proceed with 7 plans (3 build, 2 resume, 2 deploy)? [Y/n] y
```

- **Column 1 (`plan`):** Explicit targets are bold; dependencies/dependents are regular. Column padding is soft-capped at 24 cells so one outlier never widens the whole table.
- **Column 2 (`version`):** `<new>` for new installs or same-version rebuilds; `<old> -> <new>` for version changes (upgrades and downgrades alike). Soft-capped at 24 cells.
- **Column 3 (`range`):** Exact start-to-end execution range using standard Wright stage names (`<start>..<end>`, or `<step>` when single-step):
  - CAS hit: `deploy` (dim green)
  - Forge checkpoint valid through `staging`: `seal..deploy` (dim cyan)
  - Forge checkpoint resumes at `<stage>`: `<stage>..deploy` (dim cyan)
  - Full build from scratch: `fetch..deploy` (dim)
  - Non-deploy workflows (`wright build` / `--seal` / `--until` / `--fetch`): `fetch..staging`, `compile..seal`, `fetch..configure`, `fetch`.
- **Column 4 (`reason`, trailing nullable column):**
  - Explicit target: empty (or `plan changed` on plan drift)
  - Direct dependency (1 hop): `<domain> dep of <target>` where domain priority is `link > runtime > build`
  - Transitive dependency (>1 hop): `<domain> dep of <direct_parent> (for <target>)`
  - Reverse link rebuild: `links <upstream>` (or `links <direct> (for <trigger>)`)
  - Reverse inlined rebuild: `inlines <upstream>`
- **Confirmation prompt (0-space indent, binary only):** `Proceed with N plans (B build, R resume, D deploy)? [Y/n] ` (omitting zero counts; single plan: `Proceed with 1 plan? [Y/n] `; destructive removal: `Remove N parts? [y/N] `). Confirmation lines are **not** erased with cursor-up sequences; they remain cleanly in scrollback.
- **`--dry-run`:** Reuses the exact same preview rows followed by one summary line `dry-run     N plans (...)`, eliminating duplicate batch dumps.
- **`--no-cache`:** Precedes the preview with `purge       <summary>`.

### 4. Append-Only Ledger & Ephemeral Live Deck

- **TTY interactive mode:**
  - Completed plans and failures graduate immediately into the permanent append-only scrollback above the live deck (`built`, `deployed`, `inhibited`, `failed`).
  - The bottom **Live Deck** shows strictly **1 line per active worker** (`build`, `fetch`, `seal`, `deploy`) with elapsed timer and live detail (`compile [48/112] ...` or download bytes `3.8/5.4 MiB`), without wave labels.
  - Cross-wave pre-fetches render as normal active `fetch` worker rows.
  - **Height cap:** Active worker rows are capped at `min(active, (terminal_height / 2).max(4))` ordered by priority (`deploy > seal > build > fetch`), folding overflow into `+N active` on the bottom `progress` line.
  - **Bottom `progress` line (multi-plan only):** Plain text `progress    3/7 plans  1m 12s` (no ASCII bar, no wave count; omitted completely for single-plan runs).
  - **End-of-run closure:** The live deck is erased cleanly. Multi-plan runs (or single-plan runs that emitted warnings) print one `done` line (`done        4 built, 2 deployed, 1 inhibited  2m 49s`); clean single-plan runs close directly with their single outcome row (`built       hello  1.2s`).
- **Parallel failure settlement & single error boundary:**
  - A failing plan immediately graduates to scrollback with `failed`, its 2-space gutterless log tail, and `  log       <path>`. Concurrent `report_task_failure` scatter lines and duplicate post-exit error dumps are eliminated when the deck has already settled the failure.
  - When sibling plans continue after a failure (ADR-0039) or multiple plans fail, the final `failed` summary line is followed by a 1-line-per-failure index (`  <plan>  <summary> (<log_path>)`) so debugging pointers always sit at the bottom of the screen.
- **Non-TTY / CI mode:** The live deck is disabled; macro lifecycle transitions (`fetch`, `build`, `seal`, `deploy`) and terminal outcomes stream line-by-line in real time so long builds never time out in CI.
- **Verbose (`-v`) mode:** The live deck yields completely so subprocess build output streams uninterrupted.

## Positive Consequences

- Cuts vertical height by 45–70% across both single-plan and multi-plan workflows.
- Eliminates horizontal whitespace canyons, pending-wave screen overflow, and vertical drill-down jitter.
- Reveals checkpoint resumption (`compile..deploy`, `seal..deploy`) and exact dependency domains (`build`/`link`/`runtime dep of ...`) directly in the default preview without a separate verbose preview format.
- Unifies all 21 commands under one single layout grammar and eliminates dual-track ADR-0059/ADR-0061 renderer code.
- Fixes non-TTY/CI build silence during long compilations.

## Negative Consequences

- Breaking change to human-facing CLI output strings across commands and tests (`storage` moves to `stdout`; `Resolving dependencies` / `Executing` / `Summary` headers and 12-column right-aligned verbs are removed). Machine-readable `--json` outputs are unchanged.

## Rejected Alternatives & Negative Knowledge

### Why ADR-0061's Wave-Table Viewport Was Superseded

Mutating a static wave topology table in place coupled historical outcomes, live compiler output, and future pending waves into one redraw region. Waves are an internal scheduler batching mechanism, not a primary operator concern during execution; surfacing them in every row created visual clutter, height jitter, and terminal truncation.

### Why a Separate `-v` Multi-Line Preview Format Was Rejected

The flat 4-column preview (`<plan>  <version>  <start..end>  <reason>`) already conveys version transitions, execution start/end range, and direct dependency domain and parent. Adding a second multi-line `-v` preview layout would duplicate rendering logic without adding commensurate value; `-v` stays focused on streaming subprocess build output and verbose logs.

### Why Proportional ASCII Progress Bars Were Rejected

In a from-source package manager, plan build times span four orders of magnitude (0.2s for `zlib` vs 40m for `llvm`). A proportional bar like `[========>   ]` adds 20+ columns of decorative noise while actively misrepresenting remaining wall time, especially for small transactions.
