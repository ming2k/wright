---
id: ADR-0060
title: "Typed diagnostics and a single fatal-error boundary"
status: accepted
date: 2026-11-10
---

# ADR-0060: Typed diagnostics and a single fatal-error boundary

## Status

Accepted. Refines the error-reporting sections of
[ADR-0059](0059-width-safe-single-line-terminal-output.md); the visual gutter
layout (`-->`, `|`, `=`) is superseded by the gutterless indented layout in
[ADR-0061](0061-three-phase-pipeline-viewport-and-gutterless-diagnostics.md),
while the typed `Diagnostic` value and single fatal-error boundary remain in
force.

## Context

ADR-0059 introduced the diagnostic block, but the implementation still
recognized `path:`, `expected:`, `actual:`, `log:`, and `(see log: …)` by
parsing Display text. It also left several output boundaries outside the
renderer:

- the config-load failure ran before logging and printed a single line;
- Clap parse errors used Clap's renderer;
- the isolation helper returned a flat string through its status file and
  wrote setup failures directly to stderr;
- panics used the Rust default hook;
- some fatal paths logged a one-line `error:` before the terminal block,
  producing duplicate failures.

That is convention-level convergence, not architecture-level convergence.

## Decision

### One dependency-free diagnostic value

`wright-model::diagnostic::Diagnostic` is the shared value:

```rust
pub struct Diagnostic {
    pub headline: String,
    pub location: Option<PathBuf>,
    pub notes: Vec<String>,
    pub log_path: Option<PathBuf>,
    pub help: Option<String>,
}
```

It contains data only. `wright-model` remains dependency-free and performs no
I/O.

### One typed error carrier

`wright-actions::error::DiagnosticError` pairs a `Diagnostic` with an optional
`std::error::Error` source. `WrightError::Diagnostic` wraps it. Commands build
diagnostics through `WrightError::diagnostic` or
`WrightError::diagnostic_with_source`.

`util::diagnostic` walks the real source chain. When it encounters a
`DiagnosticError`, it merges the typed location, notes, log path, and help. It
never parses Display text for metadata.

### One fatal CLI boundary

`util::diagnostic::report_fatal_error` is the only fatal terminal boundary:

1. erase and stop the live progress row;
2. suppress the one-line tracing error renderer;
3. render the diagnostic block;
4. print each line through the shared stderr writer.

The binary entry point calls it once. `BatchFailures` is rendered by the same
module. A typed diagnostic nested under `task 'x' failed` keeps the task
identity as a note and promotes the package/phase headline.

### Explicit adapters at the boundaries

- **Bootstrap config error:** `report_bootstrap_error` renders a block before
  tracing exists, with no fake daily-log hint.
- **Clap syntax error:** the binary catches `Cli::try_parse`, preserves
  help/version output, and converts every other Clap error into a diagnostic
  block. Exit status is 2.
- **Panic:** the binary installs a panic hook that renders an internal-error
  block and uses a best-effort `try_lock` to stop the live row without
  deadlocking if the progress mutex was already held.
- **Isolation helper:** the helper status file carries a serializable
  `HelperDiagnostic` (headline, location, notes, log, help). The application
  converts it to `IsolationError::Diagnostic`, then to `WrightError::Diagnostic`.
  If the helper dies before writing status, its captured stderr tail is folded
  into the parent diagnostic.
- **Post-fork child errors:** setup failures still write directly to stderr
  because they run before exec with no safe tracing/allocator context. The
  parent captures that stderr into the stage log and embeds the log tail in the
  typed stage diagnostic. This is a documented process boundary, not a second
  CLI renderer.
- **Ctrl-C:** the signal handler writes the interrupt notice and flips the
  cancellation flag. The graceful path returns `WrightError::Cancelled` so
  rollback/cleanup runs, then the entry point exits with 130; a second signal
  exits directly. Cancellation never renders a fatal diagnostic block.

### Findings are not fatal errors

Non-terminal findings use `warning:` or the `Finished` summary. Per-check
failures in `check`/`doctor` are warnings; the command-level failure is the
single fatal block. The only intentional one-line error is
`report_task_failure`, emitted while batch siblings are still running; it sets
the `finding = true` tracing field. Every other ERROR event without a `verb`
is file-log only, so a new fatal path cannot accidentally create a second CLI
error renderer.

## Consequences

### Positive

- Diagnostic metadata is type-checked; adding a location or log pointer cannot
  silently depend on Display formatting.
- Every fatal CLI path has one renderer and one place to clear progress.
- Clap, bootstrap, panic, and helper failures all reach the same visual
  contract.
- Duplicate `error:` lines are removed from removal, timeout, and owner paths.
- A multi-failure batch keeps each task's typed block, including its own
  location, notes, log tail, and help, instead of collapsing them into one
  undifferentiated note list.
- The full, untruncated block is persisted as `command.diagnostic` in the
  daily log even when terminal-width truncation shortens the printed form.
- External diagnostic text is stripped of ANSI escapes and C0 control
  characters before rendering, closing a terminal-injection path.

### Negative / tradeoffs

- `Diagnostic` carries strings for notes; notes are presentation text, not
  semantic findings. Structured findings remain in `CheckIssue`.
- Helper diagnostics add a small wire structure. Non-UTF-8 paths are carried
  through `WirePath` and converted back at the parent.
- Panic rendering does not attempt to unwind or recover; it only presents the
  failure consistently.

## References

- [CLI Output & Tracing Design](../dev/tracing-output-design.md) — operational
  guide for authors adding diagnostics.
- [ADR-0059](0059-width-safe-single-line-terminal-output.md) — block layout,
  width safety, and the aggregate progress row.
- [ADR-0039](0039-batch-failure-settlement.md) — batch settlement and the
  immediate per-task notice.
