# CLI Output & Tracing Design

This page defines how Wright produces user-facing terminal output and structured
diagnostic logs. Use it when adding or changing any operator-facing message.

For the decision history see
[ADR-0021](../adr/0021-cargo-style-span-driven-output.md),
[ADR-0059](../adr/0059-width-safe-single-line-terminal-output.md), and
[ADR-0060](../adr/0060-typed-diagnostics-and-single-fatal-error-boundary.md).

## Architecture: Three Tracing Layers

Wright uses a single source of truth — `tracing` events and spans — fanned out
through three `tracing_subscriber::Layer` instances:

| Layer | Purpose | Surface |
|-------|---------|---------|
| `CliOutputLayer` | Persistent Cargo-style action lines for one-shot events | stderr |
| `ProgressLayer` | Feeds open spans into the single aggregate bottom row | stderr |
| File layer (`tracing_subscriber::fmt::layer().json()`) | Structured JSON for diagnostics | `logs_dir/wright.log.YYYY-MM-DD` |

The same `tracing::info!` / `info_span!` call drives all three. No layer is
authoritative; each subscribes to the fields it cares about. Fatal errors are
not a tracing layer: they return through `Result` and are rendered by
`util::diagnostic::report_fatal_error`.

### Span vs Event

| You want… | Use |
|-----------|-----|
| A persistent scrolling line ("we just started X") | `cli_action!(verb, fmt, args...)` |
| Work that contributes a live label to the bottom row | `cli_span!(verb, fmt, args...)` |
| A non-terminal warning/finding | `cli_warn!` |
| A fatal error block | return `Err(WrightError::diagnostic(...))` |
| File-only diagnostic (not user-facing) | `tracing::debug!` or `info!` without `verb` |

`cli_span!` also emits the matching `cli_action!` line at span open, so the
user sees both the scrolled history entry and the aggregate live label. There
is no closing scroll line — the label disappears when the span drops.

---

## 1. Scrolling Output (CliOutputLayer)

### Layout

Every event with a `verb` field renders as a Cargo-style action line:

```text
   Planning 1 package: linux-lts
    Fetching linux-7.0.6.tar.xz (linux-lts)
  Extracting linux-7.0.6.tar.xz (linux-lts)
    Building linux-lts
 Configuring linux-lts
   Compiling linux-lts
     Sealing linux-lts
   Deploying 1 part
    Finished install in 2m 45s
```

- The status word occupies exactly **12 ASCII columns, right-aligned**.
- Exactly **one space** separates the status word from the body. Never append
  a colon to a status word; colons belong only to the zero-indent `error:`
  and `warning:` prefixes.
- The body carries only the core identity (`<pkg> v<version> [phase/tag]`).
  Local paths are shortened to `~/…` or cwd-relative form before rendering.
- A line that would exceed the terminal width is truncated with `...` before
  the terminal can soft-wrap it. This preserves the 12-column channel for
  every following line.
- In verbose mode (`-v`), an over-long body wraps at word boundaries; every
  continuation line is indented by **13 spaces** (12-column status field plus
  its separator). Multi-line messages supplied by callers use the same
  hanging indent.

### Verb Lexicon

Every verb is ≤12 characters and ends in `-ing` (Rule A: present-participle
announces task initiation; the live row is the in-progress indicator) or is
one of the terminal Rule C verbs `Finished` / `Failed` / `Aborted`.

| Category | Verbs |
|----------|-------|
| Planning / scheduling | `Planning`, `Building`, `Batch` |
| Source acquisition | `Fetching`, `Verifying`, `Extracting` |
| Forge stages | `Preparing`, `Configuring`, `Compiling`, `Checking`, `Staging` |
| Per-package post-forge | `Sealing` |
| Delivery | `Deploying`, `Upgrading`, `Installing`, `Removing`, `Providing`, `Cascading` |
| Diagnostic commands | `Checking`, `Linting`, `Verifying` |
| Cache / skip | `Skipping`, `Cached`, `Cleaning`, `Purging` |
| Workflow end | `Finished` (success), `Failed` (error), `Aborted` (user interrupt), `Timing` (step-duration report) |

When a stage name is custom (user-defined in a plan), `forge::logging::stage_verb`
maps the stage to its gerund; unknown stages fall back to `Running`.

### Three Tense Rules

These come from the project style guide and apply to every CLI message.

| Rule | What | Why |
|------|------|-----|
| **A — Initiation** | Use `-ing` when work begins. The same line acts as the start announcement *and* the in-progress indicator. | One line per logical operation. No "starting X" / "running X" duplication. |
| **B — Implicit silence** | Do **not** emit a `Compiled` / `Fetched` / `Done` line when a step completes. The next stage's `-ing` line is the success signal. | Past-tense completion spam clutters history and competes visually with start lines. |
| **C — Terminal completion** | Use past-tense `Finished` / `Failed` / `Aborted` **only** for the whole workflow (install, build, doctor, etc.). | These are the punctuation marks of a session, not per-step status. |

Concrete consequence: the per-stage `info!(event = "stage.completed")` events
that fire when each forge stage ends carry no `verb` field. They go to the file
log only — the user sees the live label disappear and that is the success
signal.

---

## 2. Aggregate Progress Row (ProgressLayer)

### One line, always

The bottom of the terminal is a **single line**, regardless of how many spans
are open:

```text
    Building [========>                ] 12/45: openssl(compile), curl(configure)
```

Structure:

```text
[12-column verb] [bar] [completed/total]: [concurrent labels]
```

- Concurrent work is summarized as comma-separated `target(stage)` labels.
  At most six labels are shown; additional work is folded into `+N more`.
- The row is redrawn at most once every **50 ms** (20 FPS ceiling).
- The terminal width is re-read before every render. The usable budget is one
  cell short of the edge, so the terminal's pending auto-wrap can never fire.
  If the assembled line exceeds it, labels are shortened first and the line is
  then truncated with `...`. The row never fills the last cell or wraps.
- The row is driven by open spans. `on_new_span` registers a label,
  `on_record` updates target/byte fields, and `on_close` removes it.

### Erase/insert sequence

Persistent history and the live row share one stderr writer. Every permanent
line goes through `progress::term_println`:

1. write `\r\x1b[K` to erase the live row;
2. write the persistent line and `\n`;
3. redraw the live row only when work is still active.

On the failure path the binary calls `progress::clear()` then
`progress::stop()` before printing the diagnostic block, so the block is never
split by a stale row.

### Macro: `cli_span!`

```rust
let _s = crate::cli_span!("Compiling", "{}", plan_name);
// ... do work; the label is live this whole scope
// drop happens here; the label clears
```

The macro returns a `tracing::Span` that must be bound by name (`let _s = ...`)
so it stays alive for the scope. Do **not** call `.entered()` — `EnteredSpan`
is `!Send` and the future will fail to `tokio::spawn`. The `ProgressLayer` only
uses the span lifecycle, so whether the span is "entered" is irrelevant.

### Byte Progress

For HTTP / git downloads, record byte counts on the span:

```rust
let span = crate::cli_span!("Fetching", "{} ({})", filename, plan);
loop {
    let n = response.read(&mut buf)?;
    if n == 0 { break; }
    downloaded += n as u64;
    crate::util::progress::record_bytes(&span, downloaded, total_size);
}
```

The aggregate row remains one line. Byte counters are recorded on the same
span for transfer accounting; updates stay subject to the same 50 ms throttle.

### Non-interactive terminals

When stderr is not a TTY (pipes, CI, cron), dynamic rendering is disabled
entirely. No `\r` and no `\x1b[K` are emitted; only the persistent action and
diagnostic lines are written, one per line.

---

## 3. Failure Reporting

A command fails by returning `Err`. The binary entry point calls exactly one
fatal boundary, `util::diagnostic::report_fatal_error`:

1. `progress::clear()` and `progress::stop()` erase the live row.
2. `suppress_cli_output()` blocks any in-flight one-line error event.
3. `tracing::error!` records the structured event (file log).
4. The typed diagnostic chain is rendered by `util::diagnostic`.
5. Each line is printed through `progress::term_println`.

### Typed diagnostics

`wright_model::diagnostic::Diagnostic` is the shared, dependency-free value:

```rust
pub struct Diagnostic {
    pub headline: String,
    pub location: Option<PathBuf>,
    pub notes: Vec<String>,
    pub log_path: Option<PathBuf>,
    pub help: Option<String>,
}
```

`WrightError::Diagnostic` wraps a `DiagnosticError` that carries the optional
`std::error::Error` source. The renderer walks the real source chain, merges
typed metadata from any `DiagnosticError`, and never parses `path:`,
`expected:`, `actual:`, `log:`, or `(see log:)` out of Display text.

A typed diagnostic nested under `task 'x' failed` keeps the task identity as
a note and promotes the package/phase headline:

```text
error: failed to build package `rocm-llvm v18.1.0` in phase `compile`
   |
   = task 'rocm-llvm' failed
   = stage 'compile' failed with exit code 1
  | [ 45%] Building CXX object lib/Support/CMakeFiles/LLVMSupport.dir/Compression.cpp.o
  | /var/tmp/build/src/Compression.cpp:24:10: fatal error: zlib.h: No such file or directory
  | compilation terminated.
  | make[2]: *** [CMakeFiles/LLVMSupport.dir/build.make:312: Compression.cpp.o] Error 1
   |
   = note: showing last 4 lines of build output
   = log:  /var/log/wright/build/rocm-llvm-18.1.0.log
   = help: rerun with `-v`; see the daily log for the full trace.
```

The blue diagnostic symbols (`-->`, `|`, `=`, `note:`, `help:`) are the only
coloured elements besides the red `error:` prefix. The body stays in the
terminal's default foreground colour. External text (subprocess output, error
payloads, plan metadata) is stripped of ANSI escapes and C0 control characters
before rendering, so it cannot inject terminal control sequences.

The renderer reads the last 20 lines of `diagnostic.log_path`. A batch report
does this for every failed task's own log path. Long log-tail rows truncate
with `...`; `= log:`, `= help:`, and `help:` rows are kept intact because they
are the actionable pointers.

### Explicit boundaries

These paths cannot use the normal `Result` boundary, so each has one adapter:

| Boundary | Adapter |
|----------|---------|
| Config load before tracing | `report_bootstrap_error` renders a block with no fake daily-log hint |
| Clap syntax error | `Cli::try_parse` error is converted to a diagnostic block; help/version keep Clap output; exit 2 |
| Panic | Binary installs a panic hook that renders an internal-error block and uses a best-effort `try_lock` to stop the live row |
| Isolation helper | Status file carries `HelperDiagnostic`; parent converts it to `IsolationError::Diagnostic`, then `WrightError::Diagnostic` |
| Post-fork child setup | Writes directly to stderr before exec; parent captures it into the stage log/tail, which the typed stage diagnostic embeds |
| Ctrl-C | Signal handler prints the interrupt notice; graceful cancellation returns `WrightError::Cancelled` for rollback/cleanup, then the entry point exits 130; a second signal exits directly |

### Findings versus fatal errors

Non-terminal findings use `warning:` and the `Finished` summary. Per-check
failures in `check`/`doctor` are warnings; the command-level failure is the
single fatal block. The only intentional one-line error is
`report_task_failure`, emitted while batch siblings are still running. It sets
the `finding = true` tracing field; every other ERROR event without a `verb`
is file-log only and cannot accidentally create a second CLI error renderer.

### Integrity failures

Verification errors use the same block:

```text
error: failed to verify integrity of `openssl-3.3.2.tar.gz`
  --> /var/cache/pkg/sources/openssl-3.3.2.tar.gz
   |
   = expected: e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855
   =   actual: 8f434346648f6b96df89dda901c5176b10a6d83961dd3c1ac88b59b2dc327aa4
   |
help: try running `wright clean --sources` to re-fetch corrupted archives
```

### Batch Settlement

Build and install run dependency levels as batches of parallel tasks. Tasks
within a batch have no inter-dependencies, so a failing task never interrupts
its siblings (see ADR-0039). While siblings are still running, the moment a
task fails `report_task_failure` emits a single zero-indent notice through the
normal ERROR path. That notice is intentionally concise; the settled block
carries the per-task log tail.

The batch then runs to completion and settles. A single typed failure
promotes its package/phase headline and keeps the task identity as a note;
more than one failure produces an aggregated block
(`format_batch_failure_report`) that keeps every failed task's typed block:

```text
error: 2 tasks failed in batch 1/3
   |
   = task 'intel-graphics-compiler' failed
      error: failed to build package `intel-graphics-compiler v2.38.2` in phase `compile`
         |
         = stage 'compile' failed with exit code 1
        | ... last 20 lines of compile.log ...
         |
         = note: showing last 20 lines of build output
         = log:  /var/log/wright/forge/.../compile.log
         = help: rerun with `-v`; see the daily log for the full trace.
   = task 'neenee' failed
      error: failed to build package `neenee v1.4.7` in phase `staging`
         |
         = stage 'staging' failed with exit code 1
        | ... last 20 lines of staging.log ...
         |
         = log:  /var/log/wright/forge/.../staging.log
   |
help: see /var/log/wright/wright.log.2026-08-14 for the full trace.
```

A settled batch with failures blocks the next batch. The immediate one-line
notice flattens the chain with `flatten_error_causes`; the aggregated report
preserves each task's typed block, including its location, notes, log tail, and
help.

---

## 4. Block Panels

Panels escape the 12-column status channel. They are left-aligned blocks and
must be printed after the live row has been erased.

### Transaction summary

`wright install` renders the resolved transaction as a borderless table
(`util::panel::format_transaction_summary`) before entering the 12-column
build flow. `--dry-run` uses the same table without the prompt; `--yes` and
non-TTY stdin skip the interactive confirmation:

```text
   Resolving dependencies...

Packages (2)          Old Version  New Version  Action
  core/zlib           1.3.0-1      1.3.1-1      upgrade
  extra/openssl       -            3.3.2-1      install

Total Download Size:  18.4 MiB
Total Build Targets:  2 packages

:: Proceed with installation? [Y/n]
```

The prompt line is included only for an interactive install without
`--yes`. Dry-run previews and non-TTY runs omit it.

---

## 5. Colour & TTY Detection

Only the basic ANSI 16-colour palette is used, so the result adapts to light
and dark terminal themes. Colour and bold are applied **only to the 12-column
status word, the `warning:` / `error:` prefix, or the diagnostic symbols in an
error block**; the body stays in the terminal's default foreground colour.

| Colour | Bold code | Elements |
|--------|-----------|----------|
| Cyan | `\x1b[1;36m` | Preparation, network I/O, verification, extraction, cleanup: `Fetching`, `Downloading`, `Downloaded`, `Verifying`, `Extracting`, `Patching`, `Updating`, `Removing`, `Cleaning`, `Purging`, `Checking`, `Linting` |
| Green | `\x1b[1;32m` | Build progression and success: `Configuring`, `Compiling`, `Building`, `Packaging`, `Installing`, `Installed`, `Finished`, plus planning/sealing/deploying verbs |
| Yellow | `\x1b[1;33m` | `warning:` prefix (zero indent) |
| Red | `\x1b[1;31m` | `error:` prefix and the terminal `Failed` / `Aborted` verbs |
| Blue | `\x1b[1;34m` | Diagnostic symbols: `-->`, vertical bar, `=`, `note:`, `help:` |

Colour policy is selected with `--color=auto|always|never`:

- `auto` (default): colour only when stderr is a TTY and `NO_COLOR` is unset.
- `always`: force colour even when stderr is redirected.
- `never`: emit no colour escapes. The dynamic row's erase/redraw control
  sequences remain when stderr is a TTY.

Follows [no-color.org](https://no-color.org). When colour is disabled, the
12-column indentation alone preserves the two-column layout, and output stays
greppable.

---

## 6. File Handler (Diagnostic Logs)

Structured JSON, one record per event, written to a rolling daily file:

```text
logs_dir/wright.log.YYYY-MM-DD
```

Each record includes `timestamp`, `level`, `target`, `trace_id`, and every
field declared on the event. The schema is stable for log aggregation
(ELK, Loki, Datadog).

Fatal failures additionally emit `command.diagnostic` at `ERROR` with a
`diagnostic` field containing the full, ANSI-free block, including every
failed task's log tail. Graceful cancellation emits `command.cancelled`.

### Example

```json
{
  "timestamp": "2026-05-15T12:00:00Z",
  "level": "INFO",
  "verb": "Compiling",
  "target": "openssl",
  "plan_name": "openssl",
  "stage_name": "compile",
  "trace_id": "abc123…"
}
```

### Style Constraints for Structured Logs

- **No sensitive data** (PII, tokens, secrets).
- **Provide context** — `plan_name`, `stage_name`, `error` fields. Single-word
  events (`"Error"`, `"Done"`) are useless to aggregators.
- **Tense matches the CLI rules** — `-ing` for in-progress, past for completed,
  silent for intermediate completion.

---

## 7. Migration Notes for Authors

If you are touching CLI output:

1. **Adding a new action line?** Pick a verb from the lexicon, use
   `cli_action!`. Keep it ≤12 chars, `-ing` ending, follow Rule B for completion.
2. **Adding a long-running operation?** Use `cli_span!` instead — it contributes
   a label to the single aggregate row without you plumbing a `ProgressBar`.
3. **Adding a warning?** Default to `cli_warn!`. If the situation is self-healing
   (we recovered, the user can't do anything), demote to `tracing::debug!` —
   warnings should be user-actionable.
4. **Adding a fatal error?** Return `Err(WrightError::diagnostic(...))` or
   `WrightError::diagnostic_with_source(...)`; never print the block yourself.
   A task failing inside a parallel batch goes through
   `report_task_failure` — never ad-hoc prints — so its notice stays consistent
   with the batch settlement report. Non-terminal findings use `cli_warn!`.
5. **Passing `ProgressBar` around?** Don't. The renderer is internal to
   `util::progress`; open a span instead.
6. **Printing a block panel?** Use `progress::term_println` (or `cli_output!`)
   so the live row is erased first. Panels are never prefixed with the
   12-column status field.
