---
id: ADR-0059
title: "Width-safe single-line terminal output and diagnostic panels"
status: superseded
date: 2026-11-10
superseded_by: ADR-0061
---

# ADR-0059: Width-safe single-line terminal output and diagnostic panels

## Status

Superseded by [ADR-0061](0061-three-phase-pipeline-viewport-and-gutterless-diagnostics.md).
Refined the live-row, colour, and failure-report sections of
[ADR-0021](0021-cargo-style-span-driven-output.md); the error-reporting
implementation was refined by
[ADR-0060](0060-typed-diagnostics-and-single-fatal-error-boundary.md).

## Context

ADR-0021 established Cargo-style, span-driven output. The first
implementation used `indicatif::MultiProgress` with one animated row per open
span. That model has three operator-visible failure modes:

1. **Multiple live rows.** A parallel batch can open many spans at once, so
   the bottom of the terminal grows into a stack of spinners. The Cargo
   contract calls for one persistent history channel and one transient row.
2. **No width contract.** A long target name or package path can exceed the
   terminal width. The terminal soft-wraps the row, `\r` returns to the wrong
   line, and every refresh pushes the display downward.
3. **Colour drift.** Every action verb was rendered bold green. Preparation,
   network I/O, verification, and removal were indistinguishable from build
   progression, and failure diagnostics did not use the conventional
   `-->` / `|` / `=` block.

The failure path also emitted a `Caused by:` paragraph rather than the block
layout operators expect from rustc/cargo diagnostics.

## Decision

Use a single aggregate progress row and a width-aware status renderer.

### Status lines

- A status word occupies exactly 12 ASCII columns, right-aligned, followed by
  one space and the compact body.
- Local paths in status bodies are shortened to `~/…` or cwd-relative form.
- A status line that would exceed the terminal width is truncated with `...`.
  In verbose mode it wraps at word boundaries with a 13-space hanging indent.
- Colour is limited to the status word, using the basic ANSI 16-colour
  palette: bold cyan for preparation/network/verification/removal, bold green
  for build progression and success, bold red for terminal failures. Warning
  and error prefixes are bold yellow and bold red; diagnostic symbols are bold
  blue.

### Progress row

- The bottom row is always one line:
  `[12-column verb] [bar] [completed/total]: [labels]`.
- Concurrent spans contribute comma-separated `target(stage)` labels; no
  per-span rows exist.
- The terminal width is re-read before every render. Labels are shortened
  first, then the whole row is truncated with `...`; the row never wraps.
- Redraws are throttled to one per 50 ms.
- Permanent lines erase the row with `\r\x1b[K`, print the line plus `\n`, and
  redraw only while work remains.
- Non-TTY stderr disables the row entirely: no `\r` and no `\x1b[K`.

### Diagnostics and panels

- Failure output is a zero-indent block with `error:`, optional `-->`
  location, `|` context lines, `=` notes, and `help:`.
- Stage failures read the last 20 lines of the stage log and embed them in the
  block; integrity failures carry `path:`, `expected:`, and `actual:` fields.
- Transaction previews are borderless left-aligned panels, printed after the
  live row is erased. `install` prints the resolved table before the build
  flow and prompts `:: Proceed with installation? [Y/n]` on an interactive
  terminal; `--yes` and non-TTY stdin skip the prompt.

### Colour policy

`--color=auto|always|never` selects the policy. `auto` requires a TTY and an
unset `NO_COLOR`; `always` forces colour; `never` emits no colour escapes.
Cursor erase/redraw sequences for the live row remain when stderr is a TTY.

## Consequences

### Positive

- One live row remains legible at any concurrency level.
- Width truncation prevents soft-wrap corruption of the 12-column channel.
- Colour categories communicate phase and severity at a glance without
  hard-coded RGB values.
- Failure panels point at the exact log and the next user action.

### Negative / tradeoffs

- The aggregate row shows only the first six labels; the rest are folded into
  `+N more`. Per-span byte bars are no longer visible as separate rows.
- Width truncation can hide the tail of a long status body in non-verbose
  mode; `-v` wrapping or the file log is the escape hatch.
- The renderer is process-global, like the tracing subscriber it serves.

## References

- [CLI Output & Tracing Design](../dev/tracing-output-design.md) — operational
  guide for authors adding CLI messages.
- [ADR-0021](0021-cargo-style-span-driven-output.md) — span-driven action
  model and tense rules.
- [ADR-0039](0039-batch-failure-settlement.md) — batch failure settlement.
