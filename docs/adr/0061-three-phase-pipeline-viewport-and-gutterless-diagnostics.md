---
id: ADR-0061
title: "Three-phase pipeline viewport, causal resolution table, and gutterless diagnostics"
status: accepted
date: 2026-11-15
scope: [core/model, core/resolve, core/sandbox, core/actions, cli]
superseded_by: null
negative_knowledge: true
---

# 0061. Three-phase pipeline viewport, causal resolution table, and gutterless diagnostics

- Status: Accepted (supersedes [ADR-0059](0059-width-safe-single-line-terminal-output.md); refines the visual layout of [ADR-0021](0021-cargo-style-span-driven-output.md) and [ADR-0060](0060-typed-diagnostics-and-single-fatal-error-boundary.md); Stage 1 row layout extended by [ADR-0062](0062-install-route-column-in-resolution-table.md))
- Date: 2026-11-15
- Deciders: Core Engineering Team

---

## Context and Problem Statement

`wright install`, `wright upgrade`, and `wright build` execute a multi-wave directed acyclic graph (DAG) of source fetches, sandboxed builds, archive seals, and root deployments. Under [ADR-0059](0059-width-safe-single-line-terminal-output.md), terminal output relied on a stream of 12-column Cargo-style action verbs above a single aggregate bottom progress row (`[12-col verb] [bar] [completed/total]: [labels]`), paired with a Pacman-inspired transaction table and rustc-style `-->` / `|` / `=` diagnostic blocks.

In practice, that model suffered from five structural deficiencies:

1. **Loss of DAG and wave topology during execution.** Collapsing concurrent plans and waves into one comma-separated bottom row (`openssl(compile), curl(configure)`) hid which wave was active, which downstream waves were waiting on which upstream blockers, which plans were cache hits (`restore -> deploy`) versus source builds (`fetch -> build -> seal -> deploy`), and whether future waves were already pre-fetching sources in parallel.
2. **Scrolling action spam vs. in-place state progression.** Every stage transition (`Fetching`, `Verifying`, `Extracting`, `Preparing`, `Configuring`, `Compiling`, `Staging`, `Sealing`, `Deploying`) emitted a new scrolling line per plan. A 10-plan transaction generated ~80 lines of scrolling history that repeated plan names instead of advancing a per-plan pipeline in place.
3. **Opaque transaction preview.** The `Packages (N) / Old Version / New Version / Action` table flattened explicit targets, transitive dependencies, and reverse-dependency rebuilds into one alphabetical list, rendered `none -> <ver>` noise for new installs, and omitted the causal dependency path explaining *why* each non-target plan entered the transaction.
4. **Decorative visual noise and broken copy-paste in diagnostics.** Rustc-style `|` and `=` gutters are designed for pointing at line/column spans inside a source file. Package build failures are command/stage failures (`compile exited with code 2`) followed by compiler or linker stderr. Prefixing 20 lines of build output with `  | ` broke mouse selection and copy-paste into editors or search engines, and disconnected the failure from the wave/node where it occurred.
5. **Fetch serialized behind wave barriers.** `Foundry::build` coupled source fetching (`Charge::prepare`) to each wave's build execution, preventing Wave 2+ plans from downloading sources concurrently while Wave 1 was compiling.

## Decision Drivers

- **Orthogonal three-phase narrative:** Separate *what will happen and why* (`Resolving dependencies`), *how the pipeline is progressing* (`Executing`), and *what the final outcome is* (`Summary`).
- **Zero decorative symbols:** Eliminate ASCII/Unicode box-drawing lines (`─`, `│`, `├─`), status icons (`✓`, `▶`, `⏸`), `::` prefixes, parentheses `()`, and diagnostic gutters (`|`, `=`, `-->`). Rely strictly on `0 / 2 / 4`-space indentation, dynamic left-aligned column widths, typographic hierarchy (bold/regular/dim, semantic ANSI 16 colors), and `->`.
- **Main-screen scrollback preservation:** Never enter the terminal Alternate Screen (`\x1b[?1049h`). Completed waves must graduate permanently into native terminal scrollback so output survives process exit and remains searchable and copy-pasteable.
- **2D pipeline node drill-down:** Keep the horizontal macro-pipeline fixed (`fetch -> build -> seal -> deploy` or `restore -> deploy`) and project active micro-stage activity (`prepare`, `configure`, `compile`, `check`, `staging`, `download`) plus a live 1-line tail vertically underneath the active node.
- **Cross-wave parallel pre-fetch:** Overlap network I/O for all waves with CPU compilation of early waves, reflecting pre-fetch progress live in pending wave rows.

## Considered Options

- **Option 1: Three-phase structured CLI with wave-graduating inline viewport, 2D node drill-down, and gutterless diagnostics.**
- **Option 2: Full-screen Alternate-Screen TUI (`ratatui` / `crossterm`).**
- **Option 3: Unified single-table view merging resolution metadata and execution progress into a 4-column table.**
- **Option 4: Horizontal chain expansion (`fetch -> prepare -> configure -> compile -> seal -> deploy`).**

## Decision Outcome

Chosen option: **Option 1**, because it preserves native terminal scrollback and mouse copy-paste, separates causal resolution from pipeline execution, prevents horizontal line-wrap by projecting build sub-stages vertically, bounds the mutable ANSI redraw region via wave watermark graduation, and eliminates decorative gutter clutter.

### 1. Three Orthogonal Top-Level Sections

Interactive and non-interactive pipeline workflows (`install`, `upgrade`, `build`) organize output into three top-level sections at 0-space indent, separated by **1 blank line**, with **0 blank lines** between subgroups inside a section:

1. `Resolving dependencies`
2. `Executing`
3. `Summary`

### 2. Stage 1: `Resolving dependencies`

- **Subgroups (2-space indent):** `Targets`, `Dependencies`, `Dependents` (empty groups are omitted).
- **Rows (4-space indent, 3 left-aligned columns):** `<plan_name>  <version>  <reason>` (padded with 2 spaces between columns). [ADR-0062](0062-install-route-column-in-resolution-table.md) adds a `route` column after `version`; the rest of this layout is unchanged.
- **Version formatting:**
  - New installation or same-version rebuild: `<new_ver>` (never `none -> <ver>` or `<ver> -> <ver>`).
  - Version transition (upgrade/downgrade): `<old_ver> -> <new_ver>`.
- **Causal origin (`reason` column):**
  - `Targets`: empty (or `plan drift` when explicitly triggered by drift).
  - `Dependencies`: ordered in **DFS dependency-tree order** (parent immediately above child) and anchored from the explicit target down to the direct parent:
    - 1 hop: `from <target>`
    - 2 hops: `from <target> -> <parent>`
    - >2 hops: `from <target> -> .. -> <direct_parent>` (expanded to full chain under `-v`).
  - `Dependents`: `links <upstream>` (or `links <target> -> .. -> <upstream>`) for reverse link rebuilds, or `inlined into <upstream>` for static/inlined rebuilds.
- **Interactive confirmation prompt (0-space indent, after 1 blank line):**
  - `Proceed with N plans across M waves? [Y/n] ` (or `Proceed with N plans? [Y/n] ` when `M == 1`).
  - On interactive `Y`, the prompt line is erased in place (`\r\x1b[1A\x1b[J`) and replaced directly by `Executing`.
  - `wright upgrade` honours `--yes` / `-y` and uses the exact same `Resolving dependencies` confirmation contract as `wright install`.

### 3. Stage 2: `Executing` (Wave-Graduating Multi-Line Inline Viewport)

- **Wave subgroups (2-space indent):** `Wave 1`, `Wave 2`, ... (omitted when the execution plan has only 1 wave).
- **Watermark graduation:** Once every plan in `Wave K` reaches a terminal state, `Wave K`'s rendered lines are emitted permanently to scrollback and the mutable viewport anchor advances to `Wave K+1`. The active redraw height is clamped to `terminal_height.saturating_sub(2)` so cursor-up sequences (`\r\x1b[{N}A\x1b[J`) never exceed the visible terminal window.
- **Active wave plan rows (4-space indent):**
  - Source build macro-chain (4 nodes): `fetch -> build -> seal -> deploy` (or `fetch -> build -> seal` / `fetch -> build` for `wright build`).
  - Cache-hit macro-chain (2 nodes): `restore -> deploy`.
  - Node states:
    - Completed node: dim green with settled duration (`fetch 1.2s`).
    - Active node: bold cyan (`fetch`, `restore`) or bold green (`build`, `seal`, `deploy`) with live elapsed timer (`build 01:24`).
    - Pending node: dim gray (`seal -> deploy`).
    - Completed plan row: collapses to `<plan_name>  built <total_duration>` or `<plan_name>  restored <total_duration>` (or `rebuilt <total_duration>`).
- **1-Line Vertical Drill-Down (Column 2 alignment):**
  - Directly beneath an active node, a single dim-gray line aligned with Column 2 displays `<substage> <live_tail_or_progress>`:
    - During `fetch`: `download <filename> <downloaded> / <total>`
    - During `build`: `<stage_name> <latest_sanitized_stdout_or_stderr_line>` (e.g. `compile [1842/3104] cc -Iinclude -O2 -c src/http2.c`), streamed via a line callback in `wright-sandbox`.
  - When the node finishes, its vertical drill-down line collapses automatically.
- **Pending (future) wave rows & cross-wave parallel pre-fetch:**
  - Immediately after confirmation, `Charge::fetch` + `Charge::verify` run concurrently across all non-cached plans in all waves using the shared network pool.
  - While a future wave awaits an upstream wave, its rows reflect live pre-fetch state alongside the primary blocker:
    - Currently downloading: `fetch 00:02, waiting on <blocker>` (with 1-line `download ...` below).
    - Pre-fetch complete: `fetched 0.5s, waiting on <blocker>`.
    - Cache hit: `cached, waiting on <blocker>`.
    - Not yet fetching: `waiting on <blocker>`.
    - Inhibited via ABI check: `inhibited, abi unchanged`.

### 4. Inline Failure Drill-Down and Gutterless Diagnostics

- **In-viewport failure settlement:** When a plan fails during `Executing`, its active node settles in bold red (`fetch 1.2s -> build 00:41 -> seal -> deploy`) and its vertical drill-down at Column 2 expands to show:
  1. `<substage> exited with code <code>` (or the diagnostic headline/notes),
  2. The last N lines of build output indented purely with spaces at Column 2 (no `|` or `=` characters, preserving clean multi-line mouse selection),
  3. `log <path_to_stage_log>`.
- **Sibling settlement:** Sibling plans in the same wave continue to completion ([ADR-0039](0039-batch-failure-settlement.md)); downstream waves transition to `blocked by <failed_plan>`.
- **Standalone fatal diagnostics:** Keep the single fatal error boundary and typed `wright_model::diagnostic::Diagnostic` carrier from [ADR-0060](0060-typed-diagnostics-and-single-fatal-error-boundary.md), but render standalone errors (CLI parse errors, config bootstrap errors, integrity mismatches, lock contentions) using clean 0/2/4-space indentation without `-->`, `|`, or `=` gutters:
  ```text
  error: failed to verify integrity of openssl-3.3.2.tar.gz
    location  /var/cache/pkg/sources/openssl-3.3.2.tar.gz
    expected  e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855
    actual    8f434346648f6b96df89dda901c5176b10a6d83961dd3c1ac88b59b2dc327aa4
    help      run wright clean --sources to re-fetch corrupted archives
  ```

### 5. Stage 3: `Summary`

Printed at the conclusion of execution (both on success and after failure settlement):

```text
Summary
  plans         4 built, 1 restored, 1 rebuilt, 1 inhibited
  elapsed       02m 49s
```

On failure, `plans` includes failed and blocked counts (`1 built, 1 failed, 1 restored, 5 blocked`).

### Positive Consequences

- **Instant topological clarity:** Operators see explicit targets, DFS causal dependency chains, wave barriers, parallel pre-fetch progress, cache hits, ABI inhibitions, and live build sub-stages in one cohesive grammar.
- **Bounded terminal redraws:** Wave watermark graduation guarantees that even a 200-plan transaction only redraws the active and pending waves, clamped to terminal height.
- **Zero copy-paste friction:** Pure space indentation in build failure tails and standalone diagnostics allows clean mouse selection without stripping `|` or `=` prefixes.
- **Faster end-to-end wall time:** Wave 2+ sources download in parallel while Wave 1 compiles.

### Negative Consequences

- **Multi-line ANSI cursor management:** The progress renderer must track the number of mutable lines drawn on TTY stderr and clamp to `terminal_height - 2`. Non-TTY stderr falls back to line-oriented output without cursor-up sequences.

## Rejected Alternatives & Negative Knowledge

### Why Option 2 (Full-Screen Alternate-Screen TUI) Was Discarded

Entering `\x1b[?1049h` (`ratatui` / `crossterm` full-screen mode) wipes visible output on exit unless duplicated to stdout/stderr, hijacks native terminal scrollback and mouse text selection, and risks leaving the user's shell in raw mode if a privileged sandbox child or signal terminates abnormally.

### Why Option 3 (Merging Resolution and Execution into One Table) Was Discarded

Combining `<plan>  <version>  <reason>  <pipeline_nodes>` into a single table either exceeds 80–100 columns (forcing line-wrap corruption during live redraws) or requires mutating lines above the confirmation prompt across scrollback boundaries. Repeating `<version>` and `<reason>` inside `Executing` after already printing them in `Resolving dependencies` violates DRY and wastes horizontal budget needed for the pipeline chain.

### Why Option 4 (Horizontal Sub-Stage Chain Expansion) Was Discarded

Expanding `build` horizontally into `fetch -> prepare -> configure -> compile -> check -> staging -> seal -> deploy` produces an 8-node chain (~75+ columns before timers), leaving no room for live compiler output and obscuring the 4 macro-lifecycle boundaries (`fetch`, `build`, `seal`, `deploy`). Projecting sub-stages as a 1-line vertical drill-down under `build` keeps the horizontal chain compact and leaves ~60+ columns for the live compiler tail.
