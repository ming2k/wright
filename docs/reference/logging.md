# Logging

Where Wright writes logs and how to control verbosity. For the design rationale
see [ADR-0021](../adr/0021-cargo-style-span-driven-output.md).

## Output Surfaces

| Surface | What | Where |
|---------|------|-------|
| Scrolling CLI lines | Cargo-style 12-col verb-aligned actions and `warning:` / `error:` messages | stderr |
| Transient CLI row | One aggregate progress line for all in-flight spans | bottom of terminal (stderr) |
| Diagnostic file log | Structured JSON, full event/field context | `<logs_dir>/wright.log.YYYY-MM-DD` |
| Build tool log | Per-stage stdout/stderr from build commands (`make`, etc.) | `<forge_dir>/<plan>-<version>/logs/<stage>.log` |

When stderr is not a TTY, the transient row is disabled: Wright writes only
the persistent lines, without carriage returns or erase sequences. stdout is
reserved for machine-readable query output and pipeline data.

## Colour

`--color=auto|always|never` controls colour output. `auto` (the default) emits
colour only when stderr is a TTY and `NO_COLOR` is unset. `always` forces
colour even when stderr is redirected; `never` emits no colour escapes.
Dynamic progress erase/redraw sequences remain when the row is active on a
TTY. Only the 12-column status word, the `warning:` / `error:` prefix, and the
blue diagnostic symbols are coloured.

## Verbosity

CLI verbosity and file-log verbosity are independent.

| Flag | CLI level | File level |
|------|-----------|------------|
| (none) | `info` | `debug` |
| `-v` | `debug` | `debug` |
| `-vv` | `trace` | `debug` |
| `--quiet` | `warn` | `debug` |

The file log always defaults to `debug` so a post-mortem trace is available
without re-running with `-v`. Override with `WRIGHT_LOG=<level>` for the
session (e.g. `WRIGHT_LOG=trace wright install foo`).

## Log File Location

| Field | Default | Notes |
|-------|---------|-------|
| `logs_dir` (root) | `/var/log/wright` | system-wide install |
| `logs_dir` (user) | `~/.local/state/wright` | non-root install |
| Filename | `wright.log.YYYY-MM-DD` | rolling daily via `tracing_appender::rolling::daily` |

A failed CLI command ends its diagnostic block with a `help:` row. If the
failure has no more specific help, that row points at the daily trace file.
When the failure comes from a build stage, the block also embeds the last 20
lines of that stage's build log and names the log path. A multi-failure batch
keeps each failed task's own block and log tail. Fatal errors carry a typed
`Diagnostic` (headline, location, notes, log, help); the renderer never parses
these fields out of Display text.

## Build Tool Logs

Per-stage logs land at `<forge_dir>/<plan>-<version>/logs/<stage>.log`:

| Stage | File |
|-------|------|
| `prepare` | `prepare.log` |
| `configure` | `configure.log` |
| `compile` | `compile.log` |
| `check` | `check.log` |
| `staging` | `staging.log` |

Each run **recreates** the per-stage directory, so build output is always fresh
for the most recent attempt. Older runs' build logs are not preserved — use the
diagnostic file log for cross-run history.

## Field Conventions

Events and spans use the following well-known fields. The CLI layers (scroll
and aggregate progress) read them; the file layer logs them all.

| Field | Type | Purpose |
|-------|------|---------|
| `verb` | string | Drives the 12-col scrolling verb column and the aggregate row's status word |
| `target` | string | The thing being acted on (plan, file, batch) — span field, rendered as `target(stage)` on the aggregate row |
| `plan_name` | string | Plan scope |
| `stage_name` | string | Forge stage |
| `event` | string | Stable event slug for aggregation (e.g. `forge.started`) |
| `error` | display | Underlying error — folded into the body on WARN/ERROR levels |
| `finding` | bool | Marks the immediate per-task one-line error; all other ERROR events are file-log only |
| `diagnostic` | string | Full ANSI-free fatal diagnostic block on `command.diagnostic` |
| `bytes_done` / `bytes_total` | u64 | Recorded on spans for transfer accounting; the aggregate row remains one line |
| `elapsed_secs` | f64 | Total workflow duration on the terminal `install.completed` event |
| `total_secs` / `steps` / `ok` | f64 / string / bool | Wall-clock total, compact per-step list, and outcome on the end-of-run `workflow.timing` event |
| `trace_id` | string | Per-command UUID, propagated across the call tree |
