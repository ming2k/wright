# CLI Output & Tracing Design

This page defines how Wright produces user-facing terminal output and structured
diagnostic logs. Use it when adding or changing any operator-facing message.

For the decision history see
[ADR-0021](../adr/0021-cargo-style-span-driven-output.md),
[ADR-0060](../adr/0060-typed-diagnostics-and-single-fatal-error-boundary.md), and
[ADR-0068](../adr/0068-compact-ledger-and-live-deck-cli.md).

## Architecture Overview

Wright separates terminal output along two orthogonal axes:

1. **Channel separation:** `stdout` carries pure pipeable data for query commands (`list`, `files`, `owner`, `history`, `storage`, `resolve`, `plan`, `graph`). `stderr` carries transaction previews, confirmation prompts, append-only event records, the transient live deck, warnings, and diagnostics.
2. **Lifecycle separation on `stderr`:** Completed facts append permanently into native terminal scrollback (**Append-Only Ledger**); active workers render in a height-capped transient bottom block (**Ephemeral Live Deck**) on interactive TTYs and disappear on completion.

| Component | Purpose | Surface |
|---|---|---|
| `panel::format_resolution_report` | Flat 4-column preview (`<plan>  <version>  <start..end>  [reason]`), confirmation prompt, and end-of-run summary | stderr |
| `progress::LiveDeckGuard` | Append-only completion ledger + height-capped transient bottom deck on TTY; real-time macro lifecycle stream on non-TTY/CI; silent passthrough under `-v` | stderr |
| `CliOutputLayer` | Column-12 left-aligned event lines for standalone commands and warnings | stderr |
| `ProgressLayer` | Feeds active `cli_span!` byte/stage progress into the live deck | stderr |
| `util::diagnostic` | Single fatal error boundary and gutterless column-12 diagnostic blocks | stderr |
| File layer (`tracing_subscriber::fmt::layer().json()`) | Structured JSON for diagnostics | `logs_dir/wright.log.YYYY-MM-DD` |

---

## 1. Typography & Column-12 Spine (ADR-0068)

- **Zero decorative symbols:** Never emit box-drawing characters (`─`, `│`, `├─`), status icons (`✓`, `▶`, `⏸`), proportional ASCII bars (`[=====>]`), `::` prefixes, or diagnostic gutters (`-->`, `|`, `=`).
- **Strict `0 / 2` indentation & column-12 spine:**
  - Primary records (`0` spaces): `{verb:<10}  {body}` — body begins at column 12.
  - Attached key-value fields (`2` spaces): `  {key:<8}  {value}` — value begins at column 12.
  - Attached free-text / build log tails (`2` spaces): `  {line}` — pure space indentation for clean copy-paste.
- **Main-screen preservation:** Never enter the terminal Alternate Screen (`\x1b[?1049h`).

---

## 2. Transaction Preview & Confirmation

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

- **Flat 0-indent rows:** No `Resolving dependencies`, `Targets`, `Dependencies`, or `Dependents` headings. Explicit targets render bold; dependencies and dependents are regular. `plan` and `version` columns soft-cap alignment padding at 24 cells.
- **Execution range column (`<start>..<end>` or `<step>`):**
  - `deploy` (dim green) when CAS already holds matching sealed parts.
  - `<stage>..deploy` / `seal..deploy` (dim cyan) when valid forge checkpoints let execution resume mid-pipeline.
  - `fetch..deploy` (dim) for full from-scratch builds.
  - Non-deploy workflows use their real endpoint (`fetch..staging`, `compile..seal`, `fetch..configure`, `fetch`).
- **Causal reason column (trailing nullable column):**
  - Targets: empty (or `plan changed` on drift).
  - Forward dependencies: `<domain> dep of <parent>` (1 hop) or `<domain> dep of <parent> (for <target>)` (>1 hop), with domain priority `link > runtime > build`.
  - Reverse dependents: `links <upstream>` (or `links <direct> (for <trigger>)`) or `inlines <upstream>`.
- **Confirmation prompt:** Printed flush at column 0 (`[Y/n]`, or `[y/N]` for destructive removals) and preserved in scrollback after input (no cursor-up erasure).
- **`--dry-run`:** Reuses the exact same preview rows followed by one `dry-run` summary line.

---

## 3. Append-Only Ledger & Ephemeral Live Deck

### Interactive TTY

```text
deployed    zlib  0.1s
built       perl  28.4s
built       openssl  14.6s
build       nghttp2  00:19  compile [48/112] cc -O2 -c nghttp2_session.c
fetch       ripgrep  00:03  ripgrep-14.1.1.tar.gz 3.8/5.4 MiB
progress    3/7 plans  1m 12s
```

- Completed plans append once to scrollback (`built`, `deployed`, `inhibited`, `failed`) and never move.
- Active workers render strictly **1 line per worker** in the bottom deck, capped at `min(active, (terminal_height / 2).max(4))` ordered by priority (`deploy > seal > build > fetch`), with overflow folded into `+N active` on the `progress` line.
- Single-plan runs omit the `progress` line and (when warning-free) omit a redundant `done` line.
- On completion, the live deck is erased cleanly and multi-plan runs emit one `done` line:

```text
done        4 built, 2 deployed, 1 inhibited  2m 49s
```

### Parallel Failure Settlement & Diagnostics

```text
deployed    zlib  0.1s
built       perl  28.4s
failed      nghttp2  00:19  compile exited with code 2
  nghttp2_http.c:312:18: error: implicit declaration of function 'nghttp2_downcase'
  make[2]: *** [Makefile:894: nghttp2_http.lo] Error 1
  log       /var/log/wright/build/nghttp2-1.62.0/compile.log
built       openssl  14.6s
failed      2 built, 1 failed, 1 deployed, 3 blocked  1m 24s
  nghttp2   compile exited with code 2 (/var/log/wright/build/nghttp2-1.62.0/compile.log)
```

Standalone fatal diagnostics share the identical column-12 spine:

```text
error       failed to verify integrity of openssl-3.3.2.tar.gz
  location  /var/cache/pkg/sources/openssl-3.3.2.tar.gz
  expected  e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855
  actual    8f434346648f6b96df89dda901c5176b10a6d83961dd3c1ac88b59b2dc327aa4
  help      run `wright clean --sources` to re-fetch corrupted archives
```

Keys pad to 10 visible cells (8-cell key + 2 spaces) **before** ANSI styling. `location`, `expected`, `actual`, `log`, and `help` are never truncated on a TTY: over-long values wrap with a 12-column hanging indent.

### Non-TTY / CI and `-v`

- **Non-TTY / CI:** The live deck is disabled; macro lifecycle transitions (`fetch`, `build`, `seal`, `deploy`) and terminal outcomes stream line-by-line immediately.
- **Verbose (`-v`):** The live deck yields so subprocess output streams uninterrupted.

---

## 4. Colour & TTY Detection

Only the basic ANSI 16-colour palette plus dim (`\x1b[2m`) is used, governed by `--color=auto|always|never` and `NO_COLOR`.

---

## 5. File Handler (Diagnostic Logs)

Structured JSON, one record per event, written to `logs_dir/wright.log.YYYY-MM-DD`. Fatal failures emit `command.diagnostic` at `ERROR` with the full, unbounded, ANSI-free diagnostic text.
