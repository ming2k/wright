# Plan Manifest (`plan.toml`)

Reference for every key, table, and field in a Wright plan manifest.

## Top-Level Metadata

| Field | Type | Required | Default | Description |
|-------|------|----------|---------|-------------|
| `name` | string | yes | — | Part name |
| `version` | string | no | — | Free-form version string. Omit for rolling/VCS builds. |
| `release` | integer | yes | — | Build revision (must be >= 1) |
| `epoch` | integer | no | `0` | Version epoch — overrides version comparison when upstream changes versioning scheme |
| `description` | string | yes | — | Short description (must not be empty) |
| `license` | string | yes | — | SPDX license identifier |
| `arch` | string | yes | — | Target architecture (e.g. `x86_64`) |
| `url` | string | no | — | Upstream project URL |
| `maintainer` | string | no | — | Maintainer name and email |
| `tier` | string | no | — | Dependency tier, checked against the repository's `[tiers]` policy by `wright lint` |
| `tags` | list of strings | no | `[]` | Free-form classification tags; no effect on identity or layout |

Plan and output names are flat global identifiers: no category prefixes
([ADR-0066](../adr/0066-scalable-plan-repository-architecture.md)). Group
ecosystems with prefixes (`python-*`, `perl-*`, `font-*`), parallel versions
and variants with suffixes (`gtk3`, `gtk4`, `llvm18`, `*-bin`), and resolve
rare upstream collisions with an explicit name (`nodejs`, `git-delta`) plus
`conflicts` when installed paths collide.

## Version Policy

| Field | Rule |
|-------|------|
| `version` | Tracks upstream release. Keep it identical to the upstream version string when one exists. |
| `release` | Increments **within** the same `version` when the plan changes (patches, build flags, dependencies). Resets to `1` on every `version` bump. |
| `epoch` | Increments **only** when upstream changes its versioning scheme so the new `version` would sort lower than the old one (e.g. `2024.1` → `1.0.0`). Never decreases. Default `0` can be omitted for normal releases. |

### `epoch`

Forces a part to be considered newer than any version with a lower epoch, regardless of the version string. Used when upstream changes their versioning scheme in a way that makes the new version sort lower (e.g. renaming from `2024.1` to `1.0.0`).

Only set when upstream makes a breaking versioning scheme change. Leave at `0` (or omit) for normal releases.

When non-zero, the archive filename includes it: `name-epoch:version-release-arch.wright.tar.zst`.

### Omitting `version`

When `version` is omitted:

- The field is absent from `.PARTINFO`.
- Archive filenames omit the version segment: `name-release-arch.wright.tar.zst`.
- The build directory uses a `<name>-noversion` suffix.
- Dependency version constraints automatically treat the part as satisfying all constraints.
- `wright list --long` displays `-` in place of the version.

## Plan-Level Dependencies

Declared as top-level fields; affect build planning and `wright info --deps`/`--rdeps`.

| Field | Type | Description |
|-------|------|-------------|
| `build_deps` | list of strings | Build-time dependencies mounted into the isolation environment |
| `link_deps` | list of strings | ABI-sensitive linked dependencies. Triggers rebuild on update |

Constraint operators: `>=`, `<=`, `>`, `<`, `=`.

Dependency references accept two forms:

| Form | Meaning | Example |
|------|---------|---------|
| `plan` | All outputs of `plan` | `openssl` |
| `plan:output` | Exactly one output | `llvm:llvm-libs` |

Version constraints follow the reference:

```toml
link_deps = ["pcre2 >= 10.42"]
```

`wright lint` validates dependency references against the plan index. A
reference to a plan missing from the index is a warning (acceptable only
when the target is externally provided at deploy time); a `plan:output`
reference naming an output the plan does not declare is an error and fails
the lint.

Several plans may declare the same output name, and an output may share a
name with another plan (ADR-0034). Both are tolerated — deployed part names
stay globally unique, so same-named outputs never co-exist on one system —
and lint warns about them so the overlap is deliberate.

When a plan produces multiple outputs, use `plan:output` to depend on exactly one:

```toml
build_deps = ["llvm:clang", "llvm:lld"]
```

Writing `clang` (bare plan name) would mean "all outputs of the `clang` plan," which is different from "the `clang` output of the `llvm` plan."

## Output-Level Dependencies

Runtime dependencies are declared per-output inside each `[[output]]` entry via `runtime_deps`. There is no plan-level fallback.

## Sources (`[[sources]]`)

Array-of-tables with a mandatory `type` field.

Choose the source type in this order of preference:

1. `http` — release tarballs and host-generated archives (GitHub/GitLab
   provide one for every tag and commit). Checksum-verified via `sha256` and
   bounded to a single snapshot in the source cache.
2. `git` with a tag or branch — shallow, one snapshot per pinned ref.
3. `git` with a full commit hash — fetched shallow when the server allows
   fetching by hash, otherwise via a one-off full mirror.

Either way, a `git` source is cached as a tree snapshot tarball — the
checked-out tree without git metadata (ADR-0038). Set `git_metadata = true`
when the build runs git commands in the source tree (e.g. `git submodule
update --init`); such sources are cloned into `${WORKDIR}` and bypass the
source cache.

### `type = "http"`

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `url` | string | required | Remote URL (`http://` or `https://`) |
| `sha256` | string | required | SHA-256 checksum. Use `"SKIP"` only during development or for untrusted sources |
| `as` | string | optional | Filename for the download in both the source cache and `${WORKDIR}`. Defaults to `<plan>-<basename>` in the cache and the URL basename in `${WORKDIR}` |
| `extract_to` | string | optional | Subdirectory under `${WORKDIR}` to extract/copy the file into |

### `type = "git"`

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `url` | string | required | Git repository URL |
| `ref` | string | `"HEAD"` | Branch, tag, or commit hash to check out |
| `git_metadata` | bool | `false` | Clone a real repository instead of extracting a tree snapshot. Needed by builds that run git commands in the source tree (e.g. `git submodule update --init`). Bypasses the source cache |
| `extract_to` | string | optional | Subdirectory under `${WORKDIR}` to check out into |

Named refs are fetched shallow (a single commit); commit-hash refs fall back
to a full mirror fetch when the server refuses a shallow fetch by hash.

### `type = "local"`

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `path` | string | required | Path relative to the plan directory. Must not escape the plan directory |
| `as` | string | optional | Filename for this source in both the source cache and `${WORKDIR}`. Defaults to `<plan>-<basename>` in the cache and the file's own basename in `${WORKDIR}` |
| `extract_to` | string | optional | Subdirectory under `${WORKDIR}` to copy the file into |

The file must be a regular file; directories cannot be copied into the work
directory. A `local` source is **content-addressed by the SHA-256 of its bytes**
(ADR-0054): editing the file invalidates the source cache entry, the build key,
and every stage checkpoint, so the next build re-copies and rebuilds from the
new content. It also marks the plan as drift (ADR-0055), so `wright upgrade`
re-selects it without `--force` and `wright doctor` reports it.

### Archive Handling

- Archives with supported extensions (`.tar.gz`, `.tgz`, `.tar.xz`, `.tar.bz2`, `.tar.zst`, `.tar.lz`, `.zip`) are automatically extracted during the `extract` stage.
- Non-archive files are copied to `${WORKDIR}` (or the `extract_to` subdirectory) under their original basename, or under `as` when set. The `<plan>-` prefix used in the source cache never appears in `${WORKDIR}` (ADR-0024).
- Two sources resolving to the same `${WORKDIR}` file abort the build; rename one with `as`.

## Options (`[options]`)

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `static` | bool | `false` | Build statically linked binaries |
| `debug` | bool | `false` | Build with debug info |
| `ccache` | bool | `true` | Use ccache for compilation if available |
| `env` | map of strings | `{}` | Environment variables injected into every pipeline stage |
| `memory_limit` | integer | — | Max virtual address space per build process (MB), overrides global |
| `cpu_time_limit` | integer | — | Max CPU time per build process (seconds), overrides global |
| `timeout` | integer | — | Wall-clock timeout per build stage (seconds), overrides global |
| `skip_fhs_check` | bool | `false` | Skip FHS validation after output slicing |

Per-plan values override global (`wright.toml`) settings.

## Forge Stages (`[pipeline.<stage>]`)

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `executor` | string | `"shell"` | Executor to run the script with |
| `isolation` | string | inherited | Stage-specific security isolation override |
| `env` | map of strings | `{}` | Extra environment variables |
| `script` | string | `""` | The script to execute |

The effective isolation level is resolved in this order:

1. The stage's `isolation` field, when present.
2. The selected executor's `default_isolation`, when non-empty.
3. `build.default_isolation` from `wright.toml` (`strict` by default).

The `env` field supports variable substitution in values. Changes to a
stage's script, environment, hooks, executor configuration, or effective
isolation invalidate that stage and all downstream forge checkpoints.

## Stage Order (`[pipeline_order]`)

Override the default stage order:

```toml
[pipeline_order]
stages = ["fetch", "verify", "extract", "configure", "compile", "staging"]
```

## MVP Overrides (`mvp.toml`)

Allowed top-level fields in `mvp.toml`:

- `build_deps`
- `link_deps`
- `pipeline`
- `pipeline_order`

MVP `build_deps` and `link_deps` override the top-level plan fields. Any field omitted falls back to `plan.toml`.

Resolution order for the MVP pass:

1. If `[pipeline.<stage>]` exists in `mvp.toml`, it is used.
2. Otherwise, it falls back to `[pipeline.<stage>]` in `plan.toml`.

Do not duplicate part metadata, sources, outputs, or hooks in `mvp.toml`.

## Hooks (`[[output]].hooks`)

Transaction-time scripts that run on the live system. Note that these hooks **do not run** during `wright launch`; use a folio `post-launch` or `finalize` hook for bootstrap-time work.

| Field | Type | Description |
|-------|------|-------------|
| `pre_install` | string | Run before first install |
| `post_install` | string | Run after first install |
| `post_upgrade` | string | Run after upgrade |
| `pre_remove` | string | Run before part removal |
| `post_remove` | string | Run after part removal |

## Output Modes

A plan can use either implicit or explicit output mode.

| Mode | Syntax | Use case |
|------|--------|----------|
| Default (no output section) | Omit `[[output]]` | Simple package; everything in `${STAGING_DIR}` becomes the part named after `plan.name` |
| Explicit outputs | `[[output]]` array-of-tables | Attach output metadata, split files, discard files, or enforce explicit coverage |

`[output]` table syntax is not supported. Use `[[output]]` for single-output
metadata as well as split outputs.

### `[[output]]`

| Field | Required | Notes |
|-------|----------|-------|
| `name` | No | Part name for this output. Omit or set to `""` to use `plan.name` |
| `description` | Yes for non-catch-all | Human-readable description |
| `include` | No | Glob patterns for files to claim. Omit on at most one output to define a catch-all |
| `exclude` | No | Glob patterns to exclude |
| `runtime_deps` | No | Per-output runtime dependencies |
| `hooks.*` | No | Per-output transaction hooks |
| `backup` | No | Per-output backup files |
| `replaces` | No | Per-output replacement relations |
| `conflicts` | No | Per-output conflict relations |

**Coverage rules:**

- Every staged file must be claimed by one `[[output]]`, matched by `[[discard]]`, or claimed by the optional catch-all.
- Plans with unclaimed staged files fail during output slicing.
- At most one catch-all is allowed.
- `description` is not required for catch-all outputs.

### `[[discard]]` (explicitly ignored files)

Use `[[discard]]` only with `[[output]]` mode. It is an array-of-tables even
when only one discard rule is needed.

| Field | Required | Notes |
|-------|----------|-------|
| `include` | **Yes** | Glob patterns for files to ignore |
| `exclude` | No | Glob patterns to keep out of this discard rule |
| `reason` | **Yes** | Human-readable explanation for ignoring matched files |

### Output Slicing Rules

1. Every staged file is evaluated against **all** non-catch-all `[[output]]` entries simultaneously.
2. A file matches an output when it hits any `include` pattern and does **not** hit any `exclude` pattern.
3. **Mutual exclusivity is enforced.** If a file matches more than one output, slicing fails immediately with an error listing the ambiguous file and the conflicting output names.
4. Remaining files matching `[[discard]]` are ignored.
5. The optional catch-all keeps whatever remains.
6. Any file still unclaimed fails slicing.

`[[output]]` order has no effect on slicing. Use `exclude` to carve out files that would otherwise overlap.

### Part Relations

Relations are per-output.

| Relation | Behavior |
|----------|----------|
| `replaces` | On install, silently removes any installed part in this list. One-way. Use for renames/merges. |
| `conflicts` | Mutual exclusion. Install refused while a conflicting part is present. Bidirectional. |

### Backup Files

Files listed in `backup` are treated as user-owned config files. Each entry must be a clean absolute path starting with `/` (validated by `PlanManifest::validate`):

- **On install or forced redeploy:** if the target path already exists on disk, the live file is left intact, no diversion occurs, and the incoming default is written alongside as `<path>.wnew` with a warning. If absent, the default is installed directly.
- **On upgrade:** if the live file exists on disk, it is left intact and the new default is written as `<path>.wnew` (any prior `.wnew` is backed up inside the transaction so rollback restores it). If the live file was deleted, the incoming default is installed directly.
- **On remove:** config files are not deleted.

## Default Stages

| Stage | Type | Description |
|-------|------|-------------|
| `fetch` | built-in (Charge) | Download sources and copy local files |
| `verify` | built-in (Charge) | Verify SHA-256 checksums |
| `extract` | built-in (Charge) | Extract archives, copy non-archives to `${WORKDIR}` |
| `prepare` | user | Pre-build setup (e.g. apply patches) |
| `configure` | user | Run configure scripts |
| `compile` | user | Compile the software |
| `check` | user | Run test suites |
| `staging` | user | Install files into `${STAGING_DIR}` |

Built-in stages are handled automatically. User stages are only run if defined.

Override with `[pipeline_order]`.

## Pre/Post Hooks

Any stage can have `pre_<stage>` or `post_<stage>` tables under `pipeline`. Execution order: `pre_<stage>` → `<stage>` → `post_<stage>`. They support the same fields as any pipeline stage.

## Variable Substitution

Variables use `${VAR_NAME}` syntax and are expanded in scripts, source URIs, and source `extract_to` paths. Unrecognized variables are left as-is.

| Variable | Description |
|----------|-------------|
| `${NAME}` | Current output name |
| `${VERSION}` | Version from `version` (absent if omitted) |
| `${RELEASE}` | Release number as a string |
| `${ARCH}` | Target architecture |
| `${WORKDIR}` | Extraction root directory |
| `${STAGING_DIR}` | Current output staging directory |
| `${MAIN_PART_NAME}` | Primary output name from the top-level `name` field |
| `${MAIN_STAGING_DIR}` | Primary output staging directory |
| `${WRIGHT_BUILD_PHASE}` | Current phase name (`full` or `mvp`) |
| `${WRIGHT_BOOTSTRAP_WITHOUT_<DEP>}` | Set to `1` for each dep excluded in the MVP pass |

## Path Variables

| Variable | Host value (Default) | Isolation value | Description |
|----------|----------------------|-----------------|-------------|
| `${WORKDIR}` | `/var/tmp/wright/workshop/<name>-<version>/work`¹ | `/build` | Root container for all sources |
| `${STAGING_DIR}` | `/var/tmp/wright/workshop/<name>-<version>/staging`¹ | `/output` | Installation target directory (DESTDIR) |

¹ When `version` is omitted, the directory uses `<name>-noversion`.

Inside isolation:
- `/build` is a read-write mount of the host's build work directory.
- `/output` is a read-write mount of the host `staging/` directory for build products.

After pipeline stages complete, Wright slices `staging/` into `outputs/default/`
and `outputs/<name>/` directories according to `[[output]]` rules. Slicing uses
hard links, so `staging/` remains available for inspection.

## Isolation Levels

| Level | Description |
|-------|-------------|
| `none` | No isolation. Runs directly on the host. |
| `relaxed` | Mount, PID, and UTS namespaces. Network and IPC shared with host. |
| `strict` | Everything in `relaxed` plus network and IPC namespaces. This is the default global policy. |

In `relaxed` and `strict` modes, the isolation pivots to a minimal root
filesystem backed by read-only system lower directories and a per-task
OverlayFS upper directory. Both modes bind-mount `/build` and `/output`
read-write, provide `/dev` with basic devices, mount fresh `/proc` and `/tmp`,
and set the hostname to `wright-isolation`.

Both modes require mount, PID, UTS, and user namespaces. `strict` additionally
requires network and IPC namespaces. If the kernel or execution environment
denies a required namespace, Wright stops before executing the stage. Set
`isolation = "none"` explicitly only when host execution is intended.

Isolated executors must use an absolute `command` path.

## Executors

The `executor` field on a pipeline stage selects which executor to use.

### Built-in: `shell`

Runs scripts with `/bin/bash -e -o pipefail`. Scripts are written to a temporary `.sh` file and passed as an argument to bash.

### Custom Executors

Installed as TOML files in the executor directory:

```toml
[executor]
name = "python"
description = "Python script executor"
command = "/usr/bin/python3"
args = []
delivery = "tempfile"
tempfile_extension = ".py"
required_paths = ["/usr/lib/python3"]
default_isolation = "strict"
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `name` | string | required | Executor name used in pipeline stages |
| `description` | string | `""` | Human-readable description |
| `command` | string | required | Path to the interpreter |
| `args` | list of strings | `[]` | Arguments before the script path |
| `delivery` | string | `"tempfile"` | How the script is passed to the command |
| `tempfile_extension` | string | `".sh"` | File extension for the temp script |
| `required_paths` | list of strings | `[]` | Existing absolute paths to bind-mount read-only at the same path in isolation |
| `default_isolation` | string | `""` | Isolation used when a stage omits `isolation`; empty inherits the global build default |

## Plan Repositories

Every plan root (`plans_dir` and each `extra_plans_dirs` entry) may contain a
`repo.toml` at its top level. The default primary repository looks like this:

```text
/var/lib/wright/repo/
├── repo.toml
├── README.md            # optional: anything outside plans/ is not a plan
├── plans/
│   ├── gl/glibc/plan.toml
│   └── pr/procps-ng/plan.toml
└── folios/              # system recipes (ADR-0067)
    └── base.toml
```

The descriptor:

```toml
name = "official"         # required: [a-z0-9][a-z0-9._-]*
layout = "sharded-v1"     # "scan" (default) | "sharded-v1"

[tiers]                   # optional: tier -> tiers its plans may depend on
core    = ["core"]
extra   = ["core", "extra"]
testing = ["core", "extra", "testing"]
```

Unknown keys are rejected, and every tier named in a `[tiers]` value must
itself be a key. A root without `repo.toml` is an unnamed `scan` root with no
tier policy.

### Layouts

| Layout | Placement | Lookup by name |
|--------|-----------|----------------|
| `scan` | Anywhere under the root | The root is walked once when plans are indexed |
| `sharded-v1` | Exactly `plans/<shard>/<name>/plan.toml` | One `stat` of the canonical path; no walk |

The shard is the first two characters of the name, or the whole name when it
is one character: `procps-ng` → `plans/pr/procps-ng/plan.toml`, `go` →
`plans/go/go/plan.toml`, `r` → `plans/r/r/plan.toml`. A `plan.toml` in a
`sharded-v1` root anywhere else is not indexed and is a lint error; a file at a
canonical path that declares a different `name` is an error on lookup.

### Precedence and duplicates

- Two `plan.toml` files declaring the same `name` within one root are an
  error: every command that indexes plans fails, naming both files.
- Across roots, the earliest root in `plans_dir`, `extra_plans_dirs` order
  wins. Later copies are shadowed and reported by `wright lint`.

### Tier policy

When a root's `repo.toml` defines `[tiers]`, `wright lint` warns about plans
that omit `tier`, rejects a `tier` the policy does not define, and rejects any
`build_deps`, `link_deps`, or `runtime_deps` entry whose plan declares a tier
outside `tiers[<plan tier>]` (checked when that plan's root also defines a
tier policy). Promoting a plan between tiers is a one-line `tier` change; it
never moves the file.

## Validation Rules

| Rule | Detail |
|------|--------|
| `name` | Must match `[a-z0-9][a-z0-9._+-]*`, max 64 characters (`/`, `:`, `@`, whitespace, and uppercase are not allowed) |
| `[[output]].name` | Same rule as `name` |
| `tier` | Optional. Must match `[a-z0-9][a-z0-9_-]*` |
| `tags` | Optional. Each must match `[a-z0-9][a-z0-9_-]*`; no duplicates |
| `version` | Optional. If present, must be a non-empty alphanumeric string |
| `release` | Must be >= 1 |
| `epoch` | Must be >= 0 (default 0) |
| `description` | Must not be empty |
| `license` | Must not be empty |
| `arch` | Must not be empty |
| `sha256` | Each `[[sources]]` entry has its own `sha256` (use `"SKIP"` for local paths and git sources) |

## Archive Filename Format

- With version: `{name}-{version}-{release}-{arch}.wright.tar.zst`
- Without version: `{name}-{release}-{arch}.wright.tar.zst`
- With epoch > 0: `{name}-{epoch}:{version}-{release}-{arch}.wright.tar.zst` (or `{name}-{epoch}:{release}-{arch}.wright.tar.zst` if version is absent)
