# CLI Reference

Wright provides a single unified `wright` binary. All functionality is accessed
through subcommands, organized into four groups that match the reader's intent:

- **System Management** — mutate live system state
- **Query & Inspection** — read-only introspection
- **Build & Packaging** — forge, lint, bootstrap, and image packaging workflows
- **Cache & Maintenance** — housekeeping and cleanup

## Command Privilege Classes

Every command falls into exactly one class (ADR-0044), which determines what it
may touch and what privilege it needs:

| Class | Guarantee | Commands |
|-------|-----------|----------|
| **Read** | Never writes. Opens the database read-only, creates no files, takes no process lock, runs no migrations or crash recovery. Safe for unprivileged users and concurrent with builds. | `list`, `files`, `owner`, `check`, `doctor`, `history`, `plan`, `graph`, `storage`, `lint` |
| **Local** | Writes only the forge workspace, part store, source cache, logs, and an explicit image output. Runs no crash recovery. | `resolve`, `build`, `package`, `image`, `clean` |
| **System** | Mutates the live target root and/or the installed-state database; runs crash recovery and migrations. Requires privilege. | `install`, `upgrade`, `remove`, `merge`, `provide`, `launch` |

A Read command against a database that does not exist fails with a clear error
rather than creating one; run an install (or `wright doctor --snapshot`) to initialize
state first. A Read command against a schema older than the binary also fails,
naming the command that migrates it.

## Global Options

| Flag | Description |
|------|-------------|
| `--config <PATH>` | Load configuration from this file instead of the default search path |
| `--db <PATH>` | Override the system database path |
| `-v`, `-vv` | Increase log verbosity (`-v` = debug, `-vv` = trace; default is info) |
| `--quiet` | Reduce log output to warnings and errors only |
| `--color <MODE>` | ANSI colour policy: `auto`, `always`, or `never`; `auto` requires a TTY and an unset `NO_COLOR` |

All global options may appear before or after the subcommand. `-v` and
`--quiet` conflict. Commands that operate on a target filesystem expose their
own `--root <PATH>` option.

`--root` semantics are explicit: `launch` populates a target from host plan
sources, while query, audit, and doctor commands read that target's own plans,
parts, and registry. `install`, `upgrade`, `remove`, `merge`, and `provide` root
their deployment and registry while using the host plan source/part inventory
unless a target config is supplied explicitly with `--config`.

Short flags are allocated globally, so the same letter means the same thing on
every command: `-f` = `--force`, `-n` = `--dry-run`, `-c` = `--fresh`,
`-d` = `--deps`, `-r` = `--rdeps`, `-t` = `--tree`, `-l` = `--long`,
`-o` = `--orphans`, `-p` = `--print-parts`.

## Errors and Exit Status

A failed command prints a multi-line failure report on stderr and exits with
status 1; no command exits mid-operation. Invalid command-line syntax also uses
the diagnostic block and exits with status 2. Two commands keep their own
machine contracts:

- `wright check` exits 0 when everything resolves and 1 when any check fails,
  so it is suitable for CI gates.
- `wright owner` exits 1 when any given path is unowned; with `--json` the
  JSON array is printed first and the error report goes to stderr.

Interrupting a command with SIGINT exits with status 130.

## System Management

### `wright merge <TARGET...>`

Merge part archives into the target root. Targets follow the universal
plan/output identifier: `plan` or `plan:*` reads the plan manifest and
merges every expected output archive from `parts_dir`; `output` or
`plan:output` merges the latest archive of that output. A bare name whose
archives come from several plans is ambiguous and rejected; the error
names the absolute `plan:output` forms. Use `--path` to merge explicit
archive paths instead.

| Flag | Description |
|------|-------------|
| `-f`, `--force` | Force redeploy even if already deployed |
| `-n`, `--dry-run` | Print `[dry-run] merge -> <root>` and the resolved archive list without changing anything |
| `--nodeps` | Skip runtime dependency warnings |
| `--path` | Treat arguments and stdin as explicit archive paths |
| `--root <PATH>` | Operate on this target root instead of `/` |

### `wright install <TARGET...>`

Install uninstalled plans to the local system with the full lifecycle
(`resolve → build → package → merge`; `seal` is an alias of `package`).
Targets may be plan names, plan directories, or folio names prefixed with `@`.
Automatically pulls in missing forward dependencies. Already-installed
up-to-date plans are skipped (or rebuilt with `--force`); already-installed
outdated plans are rejected with a prompt to run `wright upgrade`.

```bash
wright install zlib
wright install zlib openssl
wright install zlib --fresh
wright install zlib --no-cache
wright install @core
wright install zlib --force
```

| Flag | Description |
|------|-------------|
| `-d`, `--deps [link\|runtime\|build\|all]` | Forward dependency domain to expand; a bare `--deps` means `all`, and omitting the flag follows all domains |
| `--deps-depth [N]` | Maximum depth for forward dependency expansion (`0` means unlimited, upgrading entire bottom-up chain; bare `--deps-depth` or `--deep` defaults to `0`) |
| `-c`, `--fresh` | Wipe the forge workspace before building plans that need an install, so they forge from scratch; does not redeploy up-to-date plans |
| `--no-cache` | Cold install: transactionally purge `source_dir` and the CAS `store_dir` (a verified pinned `http` input is kept), then rebuild the selected plans from freshly fetched sources, bypassing the charge marker, forge checkpoints, staging cache, layers, CAS lookup, and deploy hash-skip. Stronger than `--fresh`; never deletes `parts_dir` archives. Preview with `-n` |
| `-f`, `--force` | Cleanly reforge and redeploy, including up-to-date plans |
| `-n`, `--dry-run` | Fully resolve the transaction and print the `Resolving dependencies` report without forging or deploying |
| `-y`, `--yes` | Skip the interactive transaction confirmation; non-TTY stdin skips it automatically |
| `--root <PATH>` | Operate on this target root instead of `/` |

### `wright upgrade <TARGET...>`

Upgrade installed plans to the latest version. When given plan names, checks if
the plan has a newer version than what is deployed, then resolves, forges,
seals, and deploys it along with reverse link dependencies (for ABI
consistency, unless `--no-rdeps` is passed). Use `all` to check every installed
plan.

A plan counts as needing an upgrade when its version triple differs, when
`plan.toml` changed, **or** when a file the plan bundles has changed — the
`[[sources]] type = "local"` files beside `plan.toml` are compared by content
address against what the deployed parts recorded (ADR-0055). Editing only such a
file is enough; `--force` is not required.

```bash
wright upgrade zlib
wright upgrade zlib --no-rdeps
wright upgrade all
wright upgrade zlib --force
wright upgrade all --no-cache
```

With `--no-cache`, `all` selects **every installed plan** rather than only the
outdated ones: the flag means "rebuild these from freshly fetched sources",
which is not a staleness judgement.

| Flag | Description |
|------|-------------|
| `-f`, `--force` | Force reforge and redeploy even if the plan version matches |
| `-c`, `--fresh` | Wipe the forge workspace before building plans that need an upgrade, so they forge from scratch; does not redeploy up-to-date plans |
| `--no-cache` | Cold rebuild: transactionally purge `source_dir` and the CAS `store_dir` (verified pinned `http` inputs are kept), then rebuild every selected plan from freshly fetched sources, bypassing all derived reuse. `all` means every installed plan |
| `-n`, `--dry-run` | Resolve the upgrade set (including reverse-dependency expansion) and print the `Resolving dependencies` report, plus the cold-build purge set when `--no-cache` is given, without building anything |
| `-y`, `--yes` | Skip the interactive transaction confirmation; non-TTY stdin skips it automatically |
| `--deps-depth [N]` | Maximum depth for forward dependency expansion (`0` means unlimited, upgrading entire bottom-up chain; bare `--deps-depth` or `--deep` defaults to `0`) |
| `-r`, `--rdeps [link\|runtime\|build\|all]` | Reverse dependency domain to expand for ABI-safe rebuilds (defaults to `link`; bare `--rdeps` means `link`) |
| `--no-rdeps` | Do not expand or rebuild reverse-dependency consumers; upgrade only the requested targets (and required forward dependencies) |
| `--rdeps-depth [N]` | Maximum depth for reverse dependency expansion (`0` means unlimited; bare `--rdeps-depth` or `--impact` defaults to `1` for 1-hop direct consumers) |
| `--no-inhibit-rebuild` | Do not inhibit reverse-dependency rebuilds even if the physical ABI probe proves backward compatibility |
| `--root <PATH>` | Operate on this target root instead of `/` |

### `wright remove <TARGET...>`

Remove deployed parts. Each target follows the universal plan/output
identifier scheme:

| Form | Addresses |
|------|-----------|
| `plan` | Every deployed output of the plan |
| `plan:*` | Every deployed output of the plan (absolute form) |
| `output` | The single deployed output |
| `plan:output` | The named output of the plan (absolute form) |

A bare name that matches a plan and an output of that same plan resolves to
the whole plan, matching `wright install <plan>`; use `plan:output` to remove
exactly one output. A bare name that matches a plan and an output of a
different plan is ambiguous and rejected; the error names the absolute forms
to use. `plan:output` membership is validated: naming the wrong plan is an
error (see [ADR-0063](../adr/0063-bare-name-containment-resolution.md)).

Removal is blocked when another deployed part depends on the target unless
`--recursive` or `--force` is used. `--dry-run` prints the expanded target
set before anything is removed.

When a target expands to more than one part, an interactive terminal prints
the exact part set and asks `Remove N parts? [y/N]`; Enter cancels. `--yes`
skips the prompt, and non-interactive stdin proceeds without one so scripts
keep working.

```bash
wright remove zlib
wright remove networkmanager        # every output of the plan
wright remove networkmanager:libnm  # one output
wright remove llvm:*
wright remove llvm --yes            # skip the confirmation
wright remove zlib --recursive
wright remove zlib --cascade
```

| Flag | Description |
|------|-------------|
| `-f`, `--force` | Force removal even if other parts depend on this one |
| `--recursive` | Recursively remove all parts that depend on the target |
| `--cascade` | Also remove orphan dependencies (auto-deployed deps) |
| `-n`, `--dry-run` | Print the ordered removal plan (recursive dependents first, cascade orphans included) without starting any transaction |
| `-y`, `--yes` | Skip the multi-part removal confirmation |
| `--root <PATH>` | Operate on this target root instead of `/` |

### `wright provide [PART] [VERSION]`

Mark a part as externally provided so dependency checks consider it satisfied.
Provided parts have no filesystem footprint; they only satisfy dependency checks.

```bash
wright provide gcc 14.2.0
wright provide --file provided-parts.txt
echo "glibc 2.40" | wright provide
```

| Flag | Description |
|------|-------------|
| `--file <FILE>` | Read `name version` pairs from a file |
| `--root <PATH>` | Record the provided part in this target root's database instead of `/` |

## Query & Inspection

### `wright list [TARGET]`

List deployed targets, plans, and parts. By default single-output plans whose output matches the plan name are listed as `plan` (e.g. `procps-ng`), while multi-output plans and differently named outputs are listed as `plan:output` (e.g. `optics:flux`, `networkmanager:libnm`). `--json` always emits the full `plan:output` target field. An optional target follows the universal plan/output identifier and narrows the rows before projection: `plan` or `plan:*` selects every deployed output of the plan, `output` or `plan:output` selects one output. Use `--plan-only` or `--part-only` to project output to a single namespace. Use `-f`/`--filter` to apply resource access graph (RAG) query filters (e.g. `leaf`, `orphan`, `provided`); a target and a filter intersect.

```bash
wright list
wright list networkmanager
wright list networkmanager:libnm
wright list -l
wright list --plan-only
wright list --part-only
wright list --filter leaf
wright list --filter orphan
wright list --filter provided
wright list --json
```

| Flag | Description |
|------|-------------|
| `TARGET` | Narrow to `plan`, `plan:*`, `output`, or `plan:output` |
| `-l`, `--long` | Show origin, version, release, and architecture |
| `--plan-only` | Output only plan names (one per line) |
| `--part-only` | Output only bare part names (one per line) |
| `-f`, `--filter <EXPR>` | Filter nodes by resource access graph query (e.g. `leaf`, `orphan`, `provided`) |
| `--json` | Emit a machine-readable JSON array of records |
| `--root <PATH>` | Query this target root instead of `/` |

### `wright files <TARGET>`

List files owned by deployed parts. The target follows the same universal
plan/output identifier scheme as `wright remove`: `plan` or `plan:*` lists
the files of every deployed output of the plan; `output` or `plan:output`
lists a single output. When a plan target resolves to multiple outputs,
each printed line is prefixed with the owning output name.

| Flag | Description |
|------|-------------|
| `--json` | Emit machine-readable JSON instead of text |
| `--root <PATH>` | Query this target root instead of `/` |

### `wright owner <FILE>...`

Show which deployed part owns each given file path. The inverse of
`wright files`: given a file, return the owning part.

Relative paths are resolved against the current directory; existing paths are
canonicalised (symlinks followed) so that lookups match the path actually
recorded in the database. A non-existent path is looked up as-is, which lets
you query files that were deleted out-of-band but still tracked.

With one argument, the part name is printed on its own line. With multiple
arguments, each result is prefixed with the resolved path (`<file>: <part>`).
If a file is claimed by more than one deployed part (a conflict surfaced by
`wright check`), every owner is printed.

Exits 1 if any of the given paths is not owned by a deployed part; with
`--json` the JSON array is printed first and the error report goes to stderr.

| Flag | Description |
|------|-------------|
| `--json` | Emit machine-readable JSON instead of text |
| `--root <PATH>` | Query this target root instead of `/` |

### `wright check [TARGET]`

Perform system health checks covering database integrity, file conflicts,
shadowed files, and runtime dependency resolution. The target follows the
universal plan/output identifier: `plan` or `plan:*` checks every deployed
output of the plan, `output` or `plan:output` checks a single output, and
no target checks the whole registry. A bare name that is also one of its
plan's outputs selects the plan.

With `--deep`, walk each deployed part's ELF binaries and verify their
`DT_NEEDED` entries.

With `--files`, verify every deployed file recorded in the database exists on
disk (and is the correct type: file/symlink/directory). Use this to detect
files deleted by external tools or partially-uninstalled parts.

| Flag | Description |
|------|-------------|
| `--deep` | Walk ELF binaries and verify `DT_NEEDED` entries |
| `--files` | Verify every deployed file exists on disk |
| `--integrity-only` | Only run integrity checks (database, file conflicts, shadows) |
| `--json` | Emit a machine-readable JSON report instead of text |
| `--root <PATH>` | Check this target root instead of `/` |

### `wright history [TARGET]`

Show part transaction history (deploy, upgrade, remove). The target follows
the universal plan/output identifier: `plan` or `plan:*` shows the merged
history of every deployed output of the plan, `output` or `plan:output`
shows a single output, and no target shows everything. A bare name that is
also one of its plan's outputs selects the plan.

| Flag | Description |
|------|-------------|
| `--json` | Emit machine-readable JSON instead of text |
| `--root <PATH>` | Query this target root instead of `/` |

### `wright doctor`

Run comprehensive system health checks, drift audits, and disaster recovery:
database integrity, file conflicts, deployed file existence, registry dependency
resolution, ELF `DT_NEEDED` verification, and a global `parts_dir` dependency
closure scan. Use after batch deployments to detect missing files, providers,
and stale dependencies. Also reports plans whose source changed since their
parts were installed (provenance drift); when a plan-source snapshot was recorded,
a unified diff between the snapshot and the current source follows the report line.

When the registry cannot be opened at all, doctor degrades rather than failing
outright (ADR-0043): the archive-closure scan still runs, the
registry-dependent checks are reported as skipped, and the command exits
non-zero with a pointer to `wright doctor --repair` or `wright doctor --restore`.

```bash
wright doctor
wright doctor --drift
wright doctor --drift --json
wright doctor --repair
wright doctor --repair --from-store -n
wright doctor --restore /var/lib/wright/wright.db.pre-migrate-v19-to-v20.bak
wright doctor --snapshot /backup/w.bak
```

| Flag | Description |
|------|-------------|
| `--drift` | Walk the managed filesystem and report unowned drift (visible alias: `--audit`) |
| `--include-dirs` | Also list directories when checking drift (default: files and symlinks only) |
| `--repair` | Rebuild the registry index from archives in inventory (`parts_dir`) |
| `--from-store` | Also consider orphaned cache copies in CAS store during repair |
| `-n`, `--dry-run` | Preview what would be rebuilt without writing changes |
| `--restore <BACKUP>` | Replace the registry database with a previously written snapshot |
| `--snapshot [PATH]` | Write a consistent standalone snapshot of the registry (default: `<db>.backup`) |
| `--json` | Emit machine-readable JSON report (with `--drift`, `--repair`, or `--snapshot`) |
| `--root <PATH>` | Diagnose this target root instead of `/` |

When the target has a `[boot]` contract (from `wright launch`), `doctor`
verifies the declared kernel, initramfs, bootloader, and required paths.
`--drift` audits `/boot` for targets that declared a contract; otherwise
`/boot` remains host-owned.

### `wright plan <TARGET>`

Print the plan source recorded when the plan's parts were sealed. The output
is the exact `plan.toml` bytes, so it round-trips onto disk even if the plan
file has since been edited or deleted:

```bash
wright plan zlib
wright plan zlib > plan.toml
```

Plans whose parts predate plan-source snapshots (ADR-0033) have none;
rebuild and re-deploy to record one.

| Flag | Description |
|------|-------------|
| `--json` | Emit machine-readable JSON instead of raw plan source |
| `--root <PATH>` | Query this target root instead of `/` |

### `wright graph`

Show the relationship graph across every discovered plan, whether or not it
is deployed. Each plan carries a state — `installed`, `outdated` (deployed
record diverges from the plan), or `missing` — and each edge carries a
dependency domain (`build`, `link`, or `runtime`). Dependency names outside
the plan set (virtual names, system libraries) appear as `external` nodes.

By default the graph prints to the terminal as a per-plan adjacency list
with a summary line. With `--web` it is served as an interactive page
instead: wright binds a loopback-only HTTP server, opens the browser
(unless `--no-open`), and serves until Ctrl-C. The page offers domain and
state filters, search, and a per-plan detail panel; it is read-only. The
server also exposes the graph as JSON at `/api/graph`, rebuilt per request.

```bash
wright graph
wright graph --web
wright graph --web --port 0 --no-open
```

| Flag | Description |
|------|-------------|
| `--web` | Serve the interactive web UI instead of terminal output |
| `--port <PORT>` | Port for `--web`; `0` picks a random free port (default `8642`) |
| `--no-open` | Do not open the browser automatically |

### JSON Output

`list`, `files`, `owner`, `history`, `plan`, `check`, `usage`, `audit`, and
`db` accept `--json`. Empty results print `[]` (`check` prints a report object
with an empty `issues` array). Output shapes:

| Command | Shape |
|---------|-------|
| `list --json` | Array of `{"name","version","release","epoch","arch","origin","plan_name"}` |
| `files --json` | `{"part","files":[...]}` for an output target; `{"plan","outputs":[{"part","files":[...]},...]}` for a plan target |
| `owner --json` | Array of `{"path","owners":[...]}` |
| `history --json` | Array of `{"timestamp","session_id","command","part","action","old_version","new_version","status"}` |
| `plan --json` | `{"plan","checksum","source"}` |
| `check --json` | `{"scope","mode","issue_count","issues":[...]}`; each issue carries a `check` tag (e.g. `missing-file`, `broken-dependency`, `unresolved-soname`) |
| `usage --json` | `{"locations":[{"location","path","bytes","entries","reclaimable_bytes","rule"}],"total_bytes","deployed_bytes","deployed_files"}` |
| `audit --json` | `{"root","scanned_files","owned_files","unowned":[{"path","kind"}],"external_parts":[...],"external_blind_spot"}` |
| `db backup --json` | `{"source","output","bytes"}` |
| `db reindex --json` | `{"plans","parts","files","dependencies"}` (or the preview shape under `-n`) |

`check --json` prints the report first and still exits 1 when issues are
found — the exit code remains the primary machine interface.

## Build & Packaging

### `wright resolve <TARGET...>`

Resolve plan names and optionally expand their dependencies or reverse
dependents. The default output is one plan name per line for use in pipelines.
Use `--tree` for a human-readable dependency forest.

```bash
wright resolve hello
wright resolve hello --deps --match=outdated
wright resolve openssl --rdeps=link --rdeps-depth=0
wright resolve hello --deps --tree
```

| Flag | Description |
|------|-------------|
| `-d`, `--deps [link\|runtime\|build\|all]` | Expand dependencies; an omitted value means `all` |
| `-r`, `--rdeps [link\|runtime\|build\|all]` | Expand reverse dependents; an omitted value means `link` |
| `--match <missing\|outdated\|installed\|all>` | Filter by installed state; may be repeated |
| `--deps-depth [N]` | Maximum depth for forward dependency expansion (`0` means unlimited; bare `--deps-depth` or `--deep` defaults to `0`) |
| `--rdeps-depth [N]` | Maximum depth for reverse dependency expansion (`0` means unlimited; bare `--rdeps-depth` or `--impact` defaults to `1` for 1-hop direct consumers) |
| `-t`, `--tree` | Render a dependency forest instead of plain plan names |

### `wright build <TARGET...>`

Build (forge) plans into staging and output directories under `forge_dir`.

```bash
wright build zlib
wright build zlib --force --fresh
wright build zlib --no-cache
wright build zlib --no-cache --dry-run
wright build freetype --until-stage=staging
```

| Flag | Description |
|------|-------------|
| `-c`, `--fresh` | Wipe the forge workspace (sources, intermediates, stage checkpoints) before building, so the forge starts from scratch |
| `-f`, `--force` | Reforge from scratch: bypass stage checkpoints and re-run all pipeline stages |
| `--no-cache` | Cold build: transactionally purge the source cache and the CAS store (verified pinned `http` inputs are kept), then rebuild from freshly fetched sources, bypassing the charge marker, stage checkpoints, staging cache, and layers. Conflicts with `--stage` and `--force-stage` |
| `-n`, `--dry-run` | Resolve and print the execution plan, plus the cold-build purge set when `--no-cache` is given, without purging, fetching, or building |
| `--stage <NAME>` | Run only the specified pipeline stages; may be repeated |
| `--force-stage <NAME>` | Force re-run of a specific stage even if its checkpoint is valid |
| `--until-stage <NAME>` | Run a normal forge pipeline and stop after the specified stage |
| `--skip-check` | Skip the pipeline `check` stage |
| `--mvp` | Forge using the MVP dependency set from mvp.toml |
| `--fetch` | Download sources only; do not forge |
| `--seal` | Seal completed builds into local part archives |
| `--checksum` | Compute and update SHA256 checksums in plan.toml |

### `wright package <TARGET...>`

Slice completed staging trees and seal them as `.wright.tar.zst` archives.
`wright seal` is an alias.

```bash
wright package hello
wright package hello --force
wright package hello --print-parts
```

| Flag | Description |
|------|-------------|
| `-f`, `--force` | Re-slice output directories before packaging |
| `-p`, `--print-parts` | Print generated archive paths to standard output |

### `wright lint [TARGET...]`

Validate plan syntax, dependency reference format, local plan and output
references, and dependency graph cycles. When no targets are specified,
lints every plan in the index (`plans_dir` and `extra_plans_dirs`).

Lint also checks repository structure and tier policy
([ADR-0066](../adr/0066-scalable-plan-repository-architecture.md); see
[Plan Repositories](plan-manifest.md#plan-repositories)):

| Code | Level | Check |
|------|-------|-------|
| `L005` | warning (`scan`) / error (`sharded-v1`) | Plan directory name differs from the plan `name` |
| `L006` | error | `plan.toml` in a `sharded-v1` root outside `plans/<shard>/<name>/plan.toml` |
| `L007` | warning / error | Tier policy: missing `tier` (warning), tier not defined in `repo.toml` (error), dependency on a tier the plan's tier may not depend on (error) |
| `L008` | warning | A plan or folio in a higher-precedence root shadows one in a lower root |
| `L009` | error | A `plan.toml` whose `name` cannot be read |
| `L010` | error | An entry in a repository's `folios/` that is not a `<name>.toml` folio file |
| `L011` | error | A folio that does not parse, declares a different `name` than its file, or lists a plan missing from the index ([ADR-0067](../adr/0067-folios-live-in-plan-repositories.md)) |

Repository structure checks (`L006`, `L008`–`L011`) cover every root,
whatever targets are given.

Dependency references are checked against the plan index: referencing a
plan missing from the index is a warning (acceptable only when the target
is externally provided at deploy time), while a `plan:output` reference
naming an output the plan does not declare is an error and fails the lint.
Lint also warns about cross-plan name collisions: an output shadowing
another plan's name, or one output name declared by several plans (such
outputs can never be deployed together; see
[ADR-0034](../adr/0034-plan-output-namespaces-and-part-layout.md)).

| Flag | Description |
|------|-------------|
| `--recursive` | Recurse into subdirectories when scanning for plans |
| `--verify` | Verify deployed part file integrity (SHA-256 checksums) |

### `wright launch`

Fill a target root from a folio manifest or from explicit plan names. Before
forging, `launch` prepares the target root with a complete Wright
infrastructure: directory skeleton, synced plans and folios, a minimal
`wright.toml`, and an initialised database. Re-running `launch` on the same
root converges drift rather than erroring.

```bash
wright launch --root /mnt/new --folio ./core.toml
wright launch --root /mnt/new --plans ./plans bash coreutils glibc
wright launch --root /mnt/new --plans ./plans @core
wright launch --root /mnt/new --plans ./plans --no-cache glibc
```

| Flag | Description |
|------|-------------|
| `--root <DIR>` | Required. The target root to fill. Must be a mount point unless `--allow-directory` is given. |
| `--folio <FILE>` | Path to a single folio manifest naming the plans to forge and deploy. Mutually exclusive with positional targets. |
| `--plans <DIR>` | Plan repository searched before `plans_dir` and `extra_plans_dirs`, for its plans and its `folios/`. Positional arguments are plan names or `@folio` references. |
| `-n`, `--dry-run` | Print deploy order, hooks, and boot contract without creating the target root or any database. |
| `-f`, `--force` | Reforge and redeploy parts that are already present in the target, and replay completed hooks. |
| `-c`, `--fresh` | Wipe forge workspaces before building plans that need forging; does not redeploy parts already present. |
| `--no-cache` | Cold launch: transactionally purge the **target root's** source cache and CAS store (verified pinned `http` inputs are kept), then rebuild from freshly fetched sources. Host caches are untouched. Preview with `-n`. |
| `--allow-directory` | Permit a plain directory that is not a mount point (image staging and tests). |
| `--allow-nonempty` | Permit a non-empty directory that is not already a Wright target. |
| `--min-free-mib <MIB>` | Required free space before launch; defaults to 64, `0` disables. |
| `--exact` | Fail if the target contains deployed plans outside the folio dependency closure. |
| `--prune` | Remove deployed plans outside the folio dependency closure through the transactional removal path. |

`launch` writes `var/lib/wright/system.toml` after a successful run. It records
the resolved plan set with registry provenance, provided externals, the boot
contract, architecture, wright version, and build timestamp. Leave the global
`--db` unset for a self-contained target; an external database path is written
into the target config but makes the target non-self-contained.

### `wright image`

Package a launched root into a system image. Image packaging is separate from
provisioning: the root can be inspected, repaired, or re-imaged without being
rebuilt.

```bash
wright image --root /mnt/staging --format squashfs --output rescue.squashfs
wright image --root /mnt/staging --format iso --output rescue.iso
```

| Flag | Description |
|------|-------------|
| `--root <DIR>` | Required. A root that contains `var/lib/wright/system.toml`. |
| `--output <FILE>` | Required. Output image path, outside the source root. |
| `--format squashfs\|iso` | Output format. `iso` requires a complete `[boot]` contract. |
| `--label <LABEL>` | ISO volume label and default live-boot label; defaults to `WRIGHT_LIVE`. |
| `--keep-build-state` | Keep parts/store/source/ledger/hook markers/workshop/logs in the image. |
| `--manifest <FILE>` | Manifest path; defaults to `<output>.wright-image.toml`. |
| `-n`, `--dry-run` | Print the `mksquashfs` and `grub-mkrescue` invocations without building. |
| `-f`, `--force` | Replace an existing output file. |

ISO assembly requires `mksquashfs` and `grub-mkrescue` on the host. Image
packaging does not synthesize a live initramfs: the `[boot]` contract must
point at a kernel and an initramfs that can mount the squashfs, and `cmdline`
must describe how (the default is `root=live:CDLABEL=<label>`). The image
manifest records the system manifest, output size, and SHA-256. Images are
local recovery artifacts, not a distribution channel (ADR-0023).

## Cache & Maintenance

### `wright storage`

Report disk usage for every location Wright owns — build workspaces, part
archives, the CAS store, the source cache, command logs, the audit ledger, and
the database file plus its WAL sidecar — together with the command that
reclaims each one (ADR-0043). Read-only.

Every row names its reclamation rule, and the discipline runs the other way
too: a location with no `storage` row has no deletion flag. Measure before you
delete.

```bash
wright storage
wright storage --json
```

| Flag | Description |
|------|-------------|
| `--json` | Emit a machine-readable JSON report instead of a table |

The registry is read best-effort: when it cannot be opened, the filesystem
rows are still reported and the deployed-footprint row is omitted with a
warning.

### `wright clean [TARGET...]`

Reclaim disk space across every location Wright owns. With no flags, only
build workspaces are removed — all of them, or those of the named plans.
Each flag adds one location with its own predicate; combine them freely.
Deletions execute immediately; pass `-n`/`--dry-run` to preview the exact
removal set and its byte total first. A real `clean` takes the same process
locks as builds and cold purges, so it waits for an in-flight build instead of
deleting its workspace or cache underneath it; the preview is lock-free because
it mutates nothing. Cache deletions (`--sources`, `--store`) use the same
journaled staging transaction as `--no-cache`; a crash leaves them either
untouched or fully purged, and the byte total is inode-aware (a CAS entry
hard-linked to a live archive reports zero reclaimed).

```bash
wright clean
wright clean hello --archives
wright clean --stale
wright clean --store --sources --older-than-days 30
wright clean --ledger --keep-builds 5
wright clean --logs -n
```

| Flag | Description |
|------|-------------|
| `--archives` | Also remove part archives sealed by the named plans (matched by archive plan metadata) |
| `--stale` | Remove only superseded (non-latest) archive versions of each (plan, output) pair; skips workspace cleanup |
| `--store` | Remove CAS store entries whose inode is shared with no part archive |
| `--sources` | Remove cached source files (re-fetched on the next build) |
| `--older-than-days <DAYS>` | With `--sources`, only remove sources older than this |
| `--ledger` | Rotate the audit ledger (per-plan build records and plan snapshots) |
| `--keep-builds <N>` | With `--ledger`, build records to keep per plan (default `10`) |
| `--keep-snapshots <N>` | With `--ledger`, plan snapshots to keep per plan (default `10`) |
| `--logs` | Also remove Wright command logs |
| `-n`, `--dry-run` | Preview what would be deleted, with byte totals, without removing anything |

`--store` reports bytes *actually* reclaimed. A CAS entry is a hard link to
the part archive it caches, so removing a still-linked entry frees nothing and
is therefore skipped; only entries whose inode survives nowhere else in
`parts_dir` are selected, and hard-linked twins are counted once.

A cold build (`--no-cache` on `build`, `install`, `upgrade`, or `launch`) is not
a cleanup command: it transactionally purges `source_dir` and `store_dir` as
part of one invocation, keeps verified pinned `http` inputs, never deletes
`parts_dir`, and bypasses reuse for the plans it builds. An interrupted purge is
journaled and either fully restored or fully finalized before the next cache
decision. Use `clean` when you want space back; use `--no-cache` when the next
build must discard unverifiable cache state (ADR-0057).

## Common Pipelines

Forge a part and deploy it:

```bash
wright build zlib
wright package zlib
wright merge zlib
```

Install with automatic dependency resolution:

```bash
wright install curl
wright install @core
wright install @core openssl
```

Register host-provided parts during LFS bootstrap:

```bash
wright provide gcc 14.2.0
wright provide glibc 2.40
```

## Porcelain vs Plumbing

Wright commands fall into two layers:

- **Porcelain** — user-facing commands that are safe to run interactively and
  produce human-readable output. Examples: `install`, `upgrade`, `doctor`,
  `check`, `launch`.
- **Plumbing** — low-level primitives intended for scripting, piping, and CI.
  They do one thing, produce machine-parseable output by default, and carry
  fewer guardrails. Examples: `resolve` (plain newline-separated plan names),
  `package` (archive creation), and `merge` (direct archive deployment).

This distinction is advisory; no command is artificially restricted from
interactive use or scripting.
