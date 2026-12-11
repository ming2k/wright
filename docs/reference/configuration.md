# Configuration

## Priority

Without `--config`, Wright loads `wright.toml` in this order:

1. `/etc/wright/wright.toml`
2. `$XDG_CONFIG_HOME/wright/wright.toml` for non-root users
3. `./wright.toml`
4. `WRIGHT_<SECTION>__<KEY>` environment variables

Higher-priority files override lower-priority ones by key.

With `--config <path>`, Wright loads that file instead of the default file
layers. Environment variables still override it.

Every section rejects unknown keys, so a typo or a removed setting (such as
`folios_dir`) fails at load instead of being ignored.

### Environment overrides

A double underscore separates the section from the key, so keys that contain
`_` stay intact:

```bash
WRIGHT_GENERAL__PLANS_DIR=/srv/repo wright lint
WRIGHT_BUILD__FORGE_DIR=/fast/forge wright build zlib
```

Variables without `__` (`WRIGHT_LOG`, `WRIGHT_ROOT`, `WRIGHT_BUILD_PHASE`) are
not configuration and are never read as overrides.

## Main Config

```toml
[general]
arch = "x86_64"
parts_dir = "/var/lib/wright/parts"
store_dir = "/var/lib/wright/store"
source_dir = "/var/lib/wright/sources"
db_path = "/var/lib/wright/wright.db"
logs_dir = "/var/log/wright"
ledger_dir = "/var/lib/wright/ledger"
executors_dir = "/etc/wright/executors"

[build]
default_isolation = "strict"
ccache = false
memory_limit = 8192
cpu_time_limit = 7200
timeout = 14400
nproc_per_isolation = 4
max_cpus = 16
stable_toolchain = ["gcc", "glibc", "binutils", "make", "bison", "flex",
                    "perl", "python", "texinfo", "m4", "sed", "gawk"]
inhibit_abi_rebuild = true

[network]
download_timeout = 300
retry_count = 3
max_concurrent_downloads = 8
```

## Important Paths

| Field | Default | Meaning |
|------|---------|---------|
| `plans_dir` | `/var/lib/wright/repo` | primary plan repository root |
| `extra_plans_dirs` | `[]` | additional plan repository roots, searched in order after `plans_dir` |
| `parts_dir` | `/var/lib/wright/parts` | local archive store |
| `store_dir` | `/var/lib/wright/store` | content-addressed storage for delivery recovery |
| `source_dir` | `/var/lib/wright/sources` | source cache (downloads and git source snapshots) |
| `db_path` | `/var/lib/wright/wright.db` | system state database |
| `logs_dir` | `/var/log/wright` | reserved operation log directory |
| `ledger_dir` | `/var/lib/wright/ledger` | per-plan audit ledger: build-cost records and plan-source snapshots (ADR-0041) |
| `executors_dir` | `/etc/wright/executors` | custom executor directory |
| `forge_dir` | `/var/tmp/wright/workshop` | build workspace root |
| `default_isolation` | `strict` | fallback isolation after stage and executor defaults |
| `ccache` | `false` | global ccache default |
| `memory_limit` | unset | virtual memory limit in MB |
| `cpu_time_limit` | unset | per-process CPU seconds |
| `timeout` | unset | per-stage wall-clock seconds |
| `nproc_per_isolation` | unset | fixed CPU budget exposed as `NPROC` |
| `max_cpus` | unset | maximum total CPUs Wright may use |
| `stable_toolchain` | (see below) | part names treated as stable for rebuild cascade decisions |
| `inhibit_abi_rebuild` | `true` | skip reverse-dependency rebuilds when ELF ABI analysis proves backward compatibility |
| `download_timeout` | `300` | network timeout in seconds |
| `retry_count` | `3` | download retry count |
| `max_concurrent_downloads` | `8` | upper bound on parallel source downloads across the whole process (prevents thundering-herd on mirror servers when many plans fetch at once) |

## Storage Layout Safety

Wright rejects a configuration in which a cache root overlaps durable state.
`source_dir` and `store_dir` must be disjoint from each other; they must not be
equal to, contain, or be contained by `parts_dir`, `db_path`, `ledger_dir`,
`logs_dir`, or `build.forge_dir`; and they must not contain `plans_dir`,
`executors_dir`, or any `extra_plans_dirs` entry. Existing paths
are canonicalised before comparison, so symlinks cannot hide an overlap. The
check runs at config load and again before a cold purge (ADR-0057).

## Notes

- `stable_toolchain` lists part names that are never treated as "outdated" when computing dependency rebuild cascades. The default list covers the core LFS bootstrap toolchain (`gcc`, `glibc`, `binutils`, `make`, etc.). Add or replace entries when your distribution uses different package names (e.g. `gcc-14` or `musl`).

- `plans_dir` defaults to `/var/lib/wright/repo` and normally does not need to
  be declared. Override it for non-root setups or a custom primary plan tree;
  it does not automatically move to a user path.
- `extra_plans_dirs` are searched after `plans_dir`, in configured order. The
  first root that has a plan wins; copies in later roots are shadowed and
  reported by `wright lint`. Each root may carry a `repo.toml`
  (see [Plan Repositories](plan-manifest.md#plan-repositories)).
- `parts_dir` is the local stock of built archives.
- `db_path` tracks the authoritative state of installed parts, files, dependencies, and build sessions.
- Lock files live under the Wright lock directory derived from `db_path`, typically `/var/lib/wright/locks/`.
- `ledger_dir` holds append-only audit data as plain files: `<plan>/builds.jsonl` (per-build cost records) and `<plan>/snapshots/` (plan-source history). Writes are advisory and never fail a build or deploy. A database redirected via `--root`/`--db` uses `<db dir>/ledger` instead of this path. Retention is opt-in via `wright clean --ledger` (preview with `-n`).
- `source_dir` caches downloaded sources and git source snapshots. It is a pure cache: `wright clean --sources` removes it (optionally `--older-than-days N`), and `--no-cache` transactionally purges it before a cold build (keeping verified pinned `http` inputs).
- `store_dir` holds the content-addressed build cache. It is also a pure cache: `wright clean --store` reclaims orphaned entries, and `--no-cache` purges the whole directory before any cold build. Neither flag deletes `parts_dir` archives.
- A cold purge journals its transaction under `<db parent>/purge/` and stages entries in hidden `.wright-purge-*` directories. An interrupted purge is restored or finalized by the next lock-holding cache command (`install`, `upgrade`, `build --no-cache`, `launch`, cache-cleaning `clean`, `db repair`).
- Process locks follow a fixed order: `wright` → `build` → `db`. `install`, `upgrade`, `clean` (not `-n`), `launch` (not `-n`), and `db` maintenance commands participate; Read-class commands (`list`, `info`, `doctor`, `lint`) take none (ADR-0044, ADR-0057, ADR-0069).
- `forge_dir` has a default and normally does not need to be declared.
  Override it only when build workspaces must live on another filesystem or
  volume.
