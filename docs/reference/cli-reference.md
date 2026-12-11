# CLI Reference

Wright provides a single unified `wright` binary. All functionality is accessed
through **12 atomic, orthogonal subcommands** organized strictly by privilege
class ([ADR-0044](../adr/0044-command-privilege-classes-and-read-only-query-path.md),
[ADR-0069](../adr/0069-atomic-orthogonal-cli-surface.md)):

- **System Management (`System`)** — mutate target rootfs and/or `wright.db`
- **Build & Workspace (`Local`)** — operate exclusively on local build workspaces, caches, or image files
- **Inspect & Diagnostics (`Read`)** — 100% read-only introspection and static validation

## Command Privilege Classes

Every command belongs to **exactly one** class, with no mixed-privilege flags:

| Class | Guarantee | Commands |
|-------|-----------|----------|
| **System** | Mutates the live/target root and/or the installed-state database; runs crash recovery and migrations (except dry runs). Requires privilege. | `install`, `upgrade`, `remove`, `launch`, `db` |
| **Local** | Writes only local build workspaces, part archives, source/CAS caches, logs, or explicit image files. Never mutates live root or `wright.db`, runs no crash recovery. | `build`, `image`, `clean` |
| **Read** | Never writes. Opens the database strictly read-only, creates no files, takes no process lock, runs no migrations or crash recovery. Safe for unprivileged users and concurrent with builds. | `list`, `info`, `doctor`, `lint` |

A Read command against a missing database fails cleanly rather than creating
one; run an install or `wright db snapshot` to initialize state first.

## Global Options

| Flag | Description |
|------|-------------|
| `--config <PATH>` | Load configuration from this file instead of the default search path |
| `--db <PATH>` | Override the system database path |
| `--root <DIR>` | Alternate target root directory (required for `launch` and `image`) |
| `-v`, `-vv` | Increase log verbosity (`-v` = debug / subprocess stream, `-vv` = trace; default is info) |
| `--quiet` | Reduce log output to warnings and errors only |
| `--color <MODE>` | ANSI colour policy: `auto`, `always`, or `never`; `auto` requires a TTY and an unset `NO_COLOR` |

All global options may appear before or after the subcommand. `-v` and
`--quiet` conflict.

`--root` semantics are explicit: `launch` populates a target root from host
plan sources, while read commands (`list`, `info`, `doctor`) and `db` maintenance
read that target's own plans, parts, and registry. `install`, `upgrade`, and
`remove` root their deployment and registry while using host plan sources and
part inventory unless `--config` overrides them.

Short flags are allocated globally and stay unique across commands:
`-f` = `--force`, `-n` = `--dry-run`, `-c` = `--fresh`, `-y` = `--yes`,
`-d` = `--deps`, `-r` = `--rdeps`, `-t` = `--tree`, `-l` = `--long`,
`-v` = `--verbose`.

## Errors and Exit Status

A failed command prints a gutterless diagnostic block on stderr and exits with
status `1`; no command calls `process::exit` mid-operation. Invalid
command-line syntax exits with status `2`. Interrupting with SIGINT exits with
status `130`.

Two read commands carry explicit machine exit contracts:

- `wright doctor` exits `0` when all selected checks pass and `1` when any
  issue is detected (suitable for CI gates).
- `wright info <path...>` (and `wright info --owner`) exits `1` when any given
  path is unowned; with `--json`, the JSON array is printed to stdout first.

---

## System Management

### `wright install <TARGET...>`

Install targets onto the system (`fetch → build → seal → deploy`). Targets may
be plan names, plan directories, folio names prefixed with `@`, or pre-built
`.wright.tar.zst` archive paths.

Passing `.wright.tar.zst` archive paths (or `--no-build` with plan/output names)
deploys sealed archives directly without invoking the builder. Already-installed
up-to-date plans are skipped (use `--force` to rebuild and redeploy);
already-installed outdated plans are rejected with a prompt to run
`wright upgrade`.

```bash
wright install zlib
wright install zlib openssl
wright install zlib --fresh
wright install zlib --no-cache
wright install @core
wright install ./zlib-1.3.1-1-x86_64.wright.tar.zst
wright install --no-build zlib
wright install zlib --force
```

| Flag | Description |
|------|-------------|
| `-d`, `--deps [link\|runtime\|build\|all]` | Forward dependency domain to expand; omitting the flag follows all domains |
| `--deps-depth [N]` | Maximum depth for forward dependency expansion (`0` means unlimited; bare `--deps-depth` defaults to `0`) |
| `--no-build` | Deploy pre-built archives from `parts_dir` without forging or expanding dependencies |
| `--nodeps` | Skip runtime dependency warnings when deploying archives or using `--no-build` |
| `-c`, `--fresh` | Wipe the forge workspace before building plans that need an install |
| `--no-cache` | Cold install: transactionally purge `source_dir` and CAS `store_dir` (keeping verified pinned `http` inputs), then rebuild from freshly fetched sources (ADR-0057) |
| `-f`, `--force` | Rebuild and redeploy even if up-to-date (or redeploy an archive) |
| `-n`, `--dry-run` | Resolve and print the flat execution preview without changing anything |
| `-y`, `--yes` | Skip the interactive transaction confirmation |

### `wright upgrade <TARGET...>`

Upgrade installed plans to the latest version along with reverse ABI
dependents (unless `--no-rdeps` is passed). Use `all` to check every installed
plan.

A plan counts as outdated when its version triple differs, `plan.toml` changed,
or any bundled local source file changed by content address (ADR-0055). With
`--no-cache`, `all` selects every installed plan for cold rebuild.

```bash
wright upgrade zlib
wright upgrade zlib --no-rdeps
wright upgrade zlib --deps-depth
wright upgrade zlib --rdeps-depth=1
wright upgrade all
wright upgrade all --no-cache
```

| Flag | Description |
|------|-------------|
| `-f`, `--force` | Force rebuild and redeploy even if the plan version matches |
| `-c`, `--fresh` | Wipe the forge workspace before building plans that need an upgrade |
| `--no-cache` | Cold rebuild: purge `source_dir` and CAS `store_dir`, bypassing all reuse |
| `-n`, `--dry-run` | Resolve and preview the upgrade set without building anything |
| `-y`, `--yes` | Skip interactive confirmation |
| `--deps-depth [N]` | Maximum forward dependency depth (`0` = unlimited; bare defaults to `0`) |
| `-r`, `--rdeps [link\|runtime\|build\|all]` | Reverse dependency domain to expand (defaults to `link`) |
| `--no-rdeps` | Disable reverse dependency expansion and rebuilds |
| `--rdeps-depth [N]` | Maximum reverse dependency depth (`0` = unlimited; bare defaults to `1`) |
| `--no-inhibit-rebuild` | Disable physical ABI probe rebuild inhibition |

### `wright remove <TARGET...>`

Remove deployed parts using the universal plan/output identifier scheme
([ADR-0063](../adr/0063-bare-name-containment-resolution.md)):

| Form | Addresses |
|------|-----------|
| `plan` / `plan:*` | Every deployed output of the plan |
| `output` / `plan:output` | One deployed output |

```bash
wright remove zlib
wright remove networkmanager
wright remove networkmanager:libnm
wright remove zlib --recursive
wright remove zlib --cascade
```

| Flag | Description |
|------|-------------|
| `-f`, `--force` | Force removal even if other parts depend on this target |
| `--recursive` | Recursively remove all parts that depend on the target |
| `--cascade` | Also remove orphan dependencies no longer needed |
| `-n`, `--dry-run` | Preview the ordered removal plan without mutating anything |
| `-y`, `--yes` | Skip the multi-part removal confirmation |

### `wright launch`

Fill and converge a target rootfs from a folio manifest or explicit targets,
verifying the `[boot]` contract and running finalize hooks
([ADR-0064](../adr/0064-system-closure-boot-contract-and-image-output.md)).
Requires global `--root <DIR>`.

```bash
wright launch --root /mnt/new --folio ./core.toml
wright launch --root /mnt/new --plans ./plans @core
wright launch --root /mnt/new --plans ./plans --no-cache glibc
```

| Flag | Description |
|------|-------------|
| `--folio <FILE>` | Path to a single folio manifest (conflicts with `--plans` and positional targets) |
| `--plans <DIR>` | Plan repository searched before configured repositories |
| `-n`, `--dry-run` | Print deploy order, hooks, and boot contract without touching the target |
| `-f`, `--force` | Reforge, redeploy, and replay completed hooks |
| `-c`, `--fresh` | Wipe forge workspaces before building |
| `--no-cache` | Cold launch: purge the target root's source cache and CAS store |
| `--allow-directory` | Permit a plain directory that is not a mount point |
| `--allow-nonempty` | Permit a non-empty directory that is not already a Wright target |
| `--min-free-mib <MIB>` | Minimum free space required in MiB (`0` disables; default `64`) |
| `--exact` | Fail if the target contains deployed plans outside the folio closure |
| `--prune` | Remove deployed plans outside the folio closure |

### `wright db <SUBCOMMAND>`

Registry database administration and disaster recovery (ADR-0043, ADR-0069):

- **`wright db repair [--from-store] [-n] [--json]`** — Rebuild the registry
  index from sealed archives in `parts_dir` (and optionally orphaned CAS copies
  with `--from-store`).
- **`wright db snapshot [PATH] [--json]`** — Write a consistent standalone
  snapshot of `wright.db` (defaults to `<db>.backup`).
- **`wright db restore <BACKUP>`** — Replace `wright.db` with a previously
  written snapshot.
- **`wright db provide [PART] [VERSION] [--file <FILE>]`** — Register
  externally provided host parts (with no filesystem footprint) to satisfy
  dependency checks.

```bash
wright db repair
wright db repair --from-store -n
wright db snapshot /backup/wright.db.bak
wright db restore /backup/wright.db.bak
wright db provide glibc 2.41
```

---

## Build & Workspace

### `wright build <TARGET...>`

Build plans in sandboxed workspaces under `forge_dir` without touching the live
root or database. Pass `--seal` to seal completed staging trees into
`.wright.tar.zst` archives in `parts_dir`.

```bash
wright build zlib
wright build zlib --seal
wright build zlib --force --fresh
wright build zlib --no-cache --dry-run
wright build freetype --until-stage=staging
wright info openssl --rdeps | wright build
```

| Flag | Description |
|------|-------------|
| `-c`, `--fresh` | Wipe the forge workspace before building |
| `-f`, `--force` | Bypass stage checkpoints and re-run all pipeline stages |
| `--no-cache` | Cold build: purge source cache and CAS store, bypassing all reuse |
| `-n`, `--dry-run` | Preview the execution plan (and cold-build purge set) without building |
| `--stage <NAME>` | Run only the specified pipeline stages (repeatable) |
| `--force-stage <NAME>` | Force re-run of a specific stage even if its checkpoint is valid |
| `--until-stage <NAME>` | Run a normal pipeline and stop after the specified stage |
| `--skip-check` | Skip the `check` stage |
| `--mvp` | Build using the MVP dependency set from `mvp.toml` |
| `--fetch` | Download sources only; do not build |
| `--seal` | Seal built staging trees into `.wright.tar.zst` part archives in `parts_dir` |
| `--checksum` | Compute and update SHA-256 checksums in `plan.toml` |

### `wright image`

Package a launched staging root (containing `var/lib/wright/system.toml`) into
a squashfs or hybrid BIOS/UEFI live ISO
([ADR-0064](../adr/0064-system-closure-boot-contract-and-image-output.md)).
Requires global `--root <DIR>`.

```bash
wright image --root /mnt/staging --format squashfs --output rescue.squashfs
wright image --root /mnt/staging --format iso --output rescue.iso
```

| Flag | Description |
|------|-------------|
| `--output <FILE>` | Required. Output image path outside the source root |
| `--format squashfs\|iso` | Output format (`iso` requires a complete `[boot]` contract) |
| `--label <LABEL>` | ISO volume label (default `WRIGHT_LIVE`) |
| `--keep-build-state` | Keep build/store/source/ledger/logs directories in the image |
| `--manifest <FILE>` | Manifest path (defaults to `<output>.wright-image.toml`) |
| `-n`, `--dry-run` | Print tool invocations without building |
| `-f`, `--force` | Replace an existing output file |

### `wright clean [TARGET...]`

Reclaim disk space across local workspaces and caches. With no flags, removes
build workspaces. Pass `-n`/`--dry-run` to preview exact paths and reclaimable
byte totals without deleting anything.

```bash
wright clean
wright clean hello --archives
wright clean --stale
wright clean --store --sources --older-than-days 30
wright clean --ledger --keep-builds 5
wright clean --all -n
```

| Flag | Description |
|------|-------------|
| `--archives` | Also remove sealed part archives for the scoped plans |
| `--stale` | Remove only superseded (non-latest) archive versions; skips workspaces |
| `--store` | Remove orphaned CAS store entries not hard-linked to any archive |
| `--sources` | Remove cached source files |
| `--older-than-days <DAYS>` | With `--sources`, remove only entries older than this |
| `--ledger` | Rotate the audit ledger (build records and snapshots) |
| `--keep-builds <N>` | With `--ledger`, build records to keep per plan (default `10`) |
| `--keep-snapshots <N>` | With `--ledger`, snapshots to keep per plan (default `10`) |
| `--logs` | Also remove Wright command log files |
| `--all` | Clean all standard reclaimable buckets (workspaces, stale archives, orphaned store, sources, ledger rotation, and logs) |
| `-n`, `--dry-run` | Preview deletions with byte totals without removing anything |

---

## Inspect & Diagnostics

### `wright list [TARGET]`

List deployed targets, plans, and parts. Single-output plans whose output
matches the plan name print as `plan`; multi-output plans print as
`plan:output`.

```bash
wright list
wright list networkmanager
wright list -l
wright list --filter leaf
wright list --filter orphan
wright list --json
```

| Flag | Description |
|------|-------------|
| `TARGET` | Narrow to `plan`, `plan:*`, `output`, or `plan:output` |
| `-l`, `--long` | Show origin, version, release, and architecture |
| `--plan-only` | Output only plan names (one per line) |
| `--part-only` | Output only bare part names (one per line) |
| `--filter <EXPR>` | Filter by DAG query (`leaf`, `orphan`, `provided`, `deps(target)`) |
| `--json` | Emit a machine-readable JSON array of records |

### `wright info [TARGET...]`

Unified read-only inspector for deployed/available targets, file ownership,
sealed plan snapshots, transaction history, and dependency topology.

Without mode flags, arguments starting with `/`, `./`, or `../` automatically
perform file ownership lookup; plan/output identifiers print a compact target
overview (version, status, footprint, direct deps, and reverse dependents).

```bash
wright info zlib                      # compact target overview
wright info zlib --files              # files owned by zlib
wright info zlib --plan               # recorded sealed plan.toml snapshot
wright info zlib --history            # transaction history for zlib
wright info --history                 # global transaction history
wright info /usr/lib/libz.so.1        # auto-detected file owner lookup
wright info zlib --deps --tree        # forward dependency forest
wright info openssl --rdeps=link      # reverse link dependents (one per line)
```

| Flag | Description |
|------|-------------|
| `--files` | List files recorded as owned by the target |
| `--plan` | Print the exact `plan.toml` snapshot recorded when sealed (ADR-0033) |
| `--history` | Show transaction history (global when no target is passed) |
| `--owner` | Explicitly treat arguments as file paths and look up owning parts |
| `-d`, `--deps [link\|runtime\|build\|all]` | Expand forward dependencies (default output: one plan per line) |
| `-r`, `--rdeps [link\|runtime\|build\|all]` | Expand reverse dependents (default: `link`) |
| `-t`, `--tree` | Render the dependency graph as a visual forest |
| `--match <missing\|outdated\|installed\|all>` | Filter resolved plans by installed state (repeatable) |
| `--deps-depth [N]` | Maximum forward dependency depth (`0` = unlimited) |
| `--rdeps-depth [N]` | Maximum reverse dependency depth (`0` = unlimited; bare defaults to `1`) |
| `--json` | Emit machine-readable JSON output |

### `wright doctor [TARGET]`

Pure read-only system health, integrity, dependency, ELF, checksum, and drift
diagnostics. Never modifies files or the database; for registry repair,
snapshots, or restore, use `wright db`.

When invoked without flags, runs full checks (database integrity, file
conflicts, deployed files, runtime deps, ELF `DT_NEEDED`, archive closure, boot
contract, and advisory plan drift). When the registry cannot be opened, degrades
gracefully and points to `wright db repair` or `wright db restore`.

```bash
wright doctor
wright doctor zlib
wright doctor --deep
wright doctor --files
wright doctor --verify
wright doctor --integrity-only --json
wright doctor --drift --json
```

| Flag | Description |
|------|-------------|
| `TARGET` | Restrict checks to `plan`, `plan:*`, `output`, or `plan:output` |
| `--deep` | Walk ELF binaries and verify `DT_NEEDED` entries against owned files |
| `--files` | Verify every recorded deployed file exists on disk |
| `--integrity-only` | Run only database integrity, conflict, and shadow checks |
| `--verify` | Verify SHA-256 checksums of deployed files against the target root |
| `--drift` | Walk the managed filesystem and report unowned file drift |
| `--include-dirs` | With `--drift`, also list unowned directories |
| `--json` | Emit a machine-readable JSON report |

### `wright lint [TARGET...]`

Pure static validation of `plan.toml` syntax, dependency references, graph
cycles, repository structure (`L005`–`L011`), and tier policy
([ADR-0066](../adr/0066-scalable-plan-repository-architecture.md),
[ADR-0067](../adr/0067-folios-live-in-plan-repositories.md); see
[Plan Repositories](plan-manifest.md#plan-repositories)). Never touches the
installed-state database; for deployed-file checksum verification use
`wright doctor --verify`.

```bash
wright lint
wright lint zlib openssl
```

---

## Common Workflows

Separated unprivileged build and privileged deploy:

```bash
wright build --seal zlib
sudo wright install --no-build zlib
# or directly from a sealed archive path:
sudo wright install ./parts/zlib/zlib-1.3.1-1-x86_64.wright.tar.zst
```

Install with automatic dependency resolution:

```bash
wright install curl
wright install @core
```

Register host-provided parts during bootstrap:

```bash
wright db provide gcc 14.2.0
wright db provide glibc 2.40
```
