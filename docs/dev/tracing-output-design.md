# CLI Output & Tracing Design

This page defines how Wright produces user-facing terminal output and structured
diagnostic logs. Use it when adding or changing any operator-facing message.

For the decision history see
[ADR-0021](../adr/0021-cargo-style-span-driven-output.md),
[ADR-0059](../adr/0059-width-safe-single-line-terminal-output.md),
[ADR-0060](../adr/0060-typed-diagnostics-and-single-fatal-error-boundary.md), and
[ADR-0061](../adr/0061-three-phase-pipeline-viewport-and-gutterless-diagnostics.md).

## Architecture Overview

Wright separates terminal output into two complementary modes driven by the same
execution engine and `tracing` instrumentation:

1. **Three-Phase Pipeline Viewport (`Resolving dependencies`, `Executing`, `Summary`)** — used by multi-plan DAG workflows (`wright install`, `wright upgrade`, `wright build`).
2. **Action & Diagnostic Stream (`CliOutputLayer`, `ProgressLayer`, `util::diagnostic`)** — used by single-step commands (`remove`, `merge`, `check`, `doctor`, `lint`, `clean`, `storage`) and verbose (`-v`) trace output.

| Layer / Component | Purpose | Surface |
|-------|---------|---------|
| `panel::format_resolution_report` | Stage 1: Causal resolution preview (`Targets`, `Dependencies`, `Dependents`) and interactive confirmation prompt | stderr |
| `progress::PipelineViewport` | Stage 2 & 3: Wave-graduating inline multi-line viewport with 2D node drill-down and final `Summary` | stderr |
| `CliOutputLayer` | Persistent action lines for non-viewport commands and verbose (`-v`) output | stderr |
| `ProgressLayer` | Feeds open spans (`cli_span!`, `record_bytes`) into the active viewport or fallback single-line bar | stderr |
| File layer (`tracing_subscriber::fmt::layer().json()`) | Structured JSON for diagnostics | `logs_dir/wright.log.YYYY-MM-DD` |

---

## 1. Typography and Zero-Decoration Rules (ADR-0061)

- **Zero decorative symbols:** Never emit box-drawing characters (`─`, `│`, `├─`), status icons (`✓`, `▶`, `⏸`), `::` prefixes, parentheses `()` around stages or versions, or rustc-style diagnostic gutters (`-->`, `|`, `=`).
- **Strict 3-level indentation:**
  - `0 spaces`: Top-level phase headers (`Resolving dependencies`, `Executing`, `Summary`), interactive confirmation prompt, and top-level `error:` / `warning:` headlines.
  - `2 spaces`: Subgroup headers (`Targets`, `Dependencies`, `Dependents`, `Wave 1`, `Wave 2`) and `Summary` / `error:` key-value fields.
  - `4 spaces`: Plan rows inside subgroups.
- **Section spacing:** 1 blank line between top-level sections (`Resolving dependencies`, `Executing`, `Summary`); 0 blank lines between subgroups inside the same section.
- **Main-screen preservation:** Never enter the terminal Alternate Screen (`\x1b[?1049h`). Completed waves graduate permanently into native terminal scrollback.

---

## 2. Three-Phase Pipeline Workflow (`install`, `upgrade`, `build`)

### Stage 1: `Resolving dependencies`

```text
Resolving dependencies
  Targets
    curl         8.9.1 -> 8.10.0  cached
    ripgrep      14.1.1           source
  Dependencies
    openssl      3.3.1 -> 3.3.2   source  from curl
    nghttp2      1.62.0           cached  from curl
    zlib         1.3.1            source  from curl -> openssl
    perl         5.40.0           source  from curl -> .. -> c-ares
  Dependents
    git          2.46.0           source  links curl

Proceed with 7 plans across 3 waves? [Y/n] 
```

- **Version column:** New installs and same-version rebuilds show `<new_ver>` (never `none -> <ver>` or `<ver> -> <ver>`). Version changes show `<old_ver> -> <new_ver>`.
- **Route column (ADR-0062):** `cached` when every output part for the plan's closure fingerprint is already in the CAS and matches its manifest (`restore -> deploy`); `source` otherwise, including volatile sources, `--force`, and `--no-cache` (`fetch -> build -> seal -> deploy`). `cached` is dim green; `source` is dim.
- **Causal chain (`reason` column):**
  - `Targets`: empty (or `plan drift` when triggered by drift).
  - `Dependencies`: sorted in DFS dependency-tree order (parent immediately above child), anchored from the explicit target (`from <target>`, `from <target> -> <parent>`, or `from <target> -> .. -> <direct_parent>` for >2 hops; `-v` shows full chain).
  - `Dependents`: `links <upstream>` or `inlined into <upstream>`.
- **Confirmation prompt:** `Proceed with N plans across M waves? [Y/n] ` (or `Proceed with N plans? [Y/n] ` when `M == 1`). On confirmation (`Y`), the prompt line is erased in place (`\r\x1b[1A\x1b[J`) and replaced by `Executing`.

### Stage 2: `Executing` (Wave-Graduating Multi-Line Viewport)

```text
Executing
  Wave 1
    zlib         restored 0.1s
    perl         built 28.4s
  Wave 2
    openssl      built 42.1s
    nghttp2      fetch 0.8s -> build 00:19 -> seal -> deploy
                 compile [48/112] cc -DHAVE_CONFIG_H -I../lib/includes -O2 -c nghttp2_session.c
  Wave 3
    curl         fetched 1.1s, waiting on nghttp2
    ripgrep      fetch 00:03, waiting on curl
                 download ripgrep-14.1.1.tar.gz 3.8 MiB / 5.4 MiB
    git          waiting on curl
```

- **Macro-pipeline nodes:**
  - Source build: `fetch -> build -> seal -> deploy` (or `fetch -> build -> seal` / `fetch -> build` for `wright build`).
  - Cache hit: `restore -> deploy`.
- **1-Line Vertical Drill-Down:** Aligned at Column 2 directly beneath the active node (`download <file> <bytes>` under `fetch`, or `<stage> <latest_output_line>` under `build`). Collapses automatically when the node completes.
- **Cross-wave parallel pre-fetch:** All non-cached plans across all waves begin `fetch` + `verify` immediately after confirmation using the network pool. Pending waves show `fetch 00:02, waiting on <blocker>` or `fetched 0.5s, waiting on <blocker>`.
- **Watermark graduation:** Once every plan in `Wave K` finishes, `Wave K` is written permanently to scrollback and the mutable redraw region advances to `Wave K+1`, clamped to `terminal_height - 2`.

### Stage 3: `Summary`

```text
Summary
  plans         4 built, 1 restored, 1 rebuilt, 1 inhibited
  elapsed       02m 49s
```

---

## 3. Inline Failure Drill-Down & Gutterless Diagnostics (ADR-0060, ADR-0061)

### In-Viewport Stage Failures

When a plan fails inside `Executing`, its active node settles in bold red and its vertical drill-down at Column 2 expands to show the exit status, pure space-indented log tail (no `|` or `=` gutter), and log path:

```text
Executing
  Wave 2
    openssl      built 42.1s
    nghttp2      fetch 0.8s -> build 00:19 -> seal -> deploy
                 compile exited with code 2
                 nghttp2_http.c:312:18: error: implicit declaration of function 'nghttp2_downcase'
                   312 |     rv = nghttp2_downcase(name, namelen);
                       |          ^~~~~~~~~~~~~~~~
                 make[2]: *** [Makefile:894: nghttp2_http.lo] Error 1
                 log /var/log/wright/build/nghttp2-1.62.0/compile.log
  Wave 3
    curl         blocked by nghttp2

Summary
  plans         2 built, 1 failed, 1 restored, 3 blocked
  elapsed       01m 09s
```

### Standalone Fatal Diagnostics

`wright_model::diagnostic::Diagnostic` and `util::diagnostic::report_fatal_error` remain the single fatal CLI boundary ([ADR-0060](../adr/0060-typed-diagnostics-and-single-fatal-error-boundary.md)), rendered with clean 2-space key-value alignment and 4-space log tails (never `-->`, `|`, or `=`):

```text
error: failed to verify integrity of openssl-3.3.2.tar.gz
  location  /var/cache/pkg/sources/openssl-3.3.2.tar.gz
  expected  e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855
  actual    8f434346648f6b96df89dda901c5176b10a6d83961dd3c1ac88b59b2dc327aa4
  help      run wright clean --sources to re-fetch corrupted archives
```

Keys pad to 10 visible cells **before** ANSI styling, so colour can never
merge a value into its key. `location`, `expected`, `actual`, `log`, and
`help` are never truncated: on a TTY an over-long value wraps with a
12-column hanging indent under the value column. The `command.diagnostic`
file record is rendered unbounded and uncoloured so each field stays on one
line for grepping.

---

## 4. Colour & TTY Detection

Only the basic ANSI 16-colour palette plus dim (`\x1b[2m`) is used:

| Style | ANSI code | Elements |
|--------|-----------|----------|
| Bold default | `\x1b[1m` | Top-level headers (`Resolving dependencies`, `Executing`, `Summary`) and active plan names |
| Bold Cyan | `\x1b[1;36m` | Active network/cache nodes (`fetch 00:03`, `restore 00:01`) and network verbs |
| Bold Green | `\x1b[1;32m` | Active build/seal/deploy nodes (`build 01:24`, `seal 00:02`, `deploy 00:01`) and settled `built` / `restored` / `rebuilt` |
| Dim Green | `\x1b[2;32m` | Completed nodes inside an active chain (`fetch 1.2s`) |
| Dim Gray | `\x1b[2m` | Subgroup headers, pending nodes (`-> seal -> deploy`), causal origin chains, waiting states, and 1-line vertical drill-downs |
| Bold Yellow | `\x1b[1;33m` | `warning:` prefix |
| Bold Red | `\x1b[1;31m` | `error:` prefix, failed node (`build 00:19`), and `<substage> exited with code <N>` |

Colour policy is selected with `--color=auto|always|never` and respects `NO_COLOR`.

---

## 5. File Handler (Diagnostic Logs)

Structured JSON, one record per event, written to `logs_dir/wright.log.YYYY-MM-DD`. Fatal failures emit `command.diagnostic` at `ERROR` with the full, ANSI-free diagnostic text.
