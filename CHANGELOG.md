# Changelog

## [5.9.1] - 2026-12-11

### Changed
- **Breaking: consolidated CLI from 21 to 12 atomic, privilege-pure commands (ADR-0069).** Commands are now grouped into System (`install`, `upgrade`, `remove`, `launch`, `db`), Local (`build`, `image`, `clean`), and Read (`list`, `info`, `doctor`, `lint`), with a global `--root` flag and globally unique short flags.
- **Overhauled terminal output and interaction (ADR-0068).** Added a flat 4-column execution preview with `<start..end>` ranges and direct-parent causal reasons, column-12 verb spine, append-only ledger with height-capped live deck, real-time CI lifecycle stream, and gutterless drill-down errors.
- **Converged `crates/wright-actions/src/operations/` 1-to-1 with the 12 CLI commands** (`install/archive`, `db/`, `info/`, `doctor/`) and replaced positional argument lists with typed request structs.

### Removed
- **Breaking: removed deprecated/consolidated subcommands and embedded web UI.** Dropped `graph --web` (along with `hyper`/`hyper-util`/`http-body-util`/`bytes`), `storage`, `merge`, `package`/`seal`, `check`, `files`, `owner`, `plan`, `history`, `provide`, and `resolve`.
- **Removed legacy `_sqlx_migrations` and `plan_snapshots` migration bridges**, severing `wright-registry` and `wright-resolve` dependencies on `wright-ledger`.

### Fixed
- **Multi-output SONAME expansion** by removing `DepRef::to_plan_output`.

## [5.9.0] - 2026-11-29

### Added
- **`scripts/install.sh`** builds a release binary and installs it with man pages and bash/zsh/fish completions, escalating with sudo or doas only when the prefix is not writable. Supports `--prefix`, `--destdir` (packaging), `--sysconfdir`, `--with-config`, `--no-build`, and `--uninstall`.
- **Plan repositories (ADR-0066).** Any plan root may carry a `repo.toml` declaring `name`, `layout` (`scan` default, or `sharded-v1`), and a `[tiers]` dependency policy. In `sharded-v1` roots a plan lives at `plans/<first two chars>/<name>/plan.toml` and is located with one `stat`, without walking the tree.
- **Optional `tier` and `tags` plan metadata**, validated as lowercase tokens (`[a-z0-9][a-z0-9_-]*`, tags unique).
- **New `wright lint` checks:** `L005` directory name differs from plan name, `L006` misplaced `sharded-v1` file, `L007` tier policy (missing tier, undefined tier, forbidden tier dependency, including `mvp.toml` overrides and bare output references), `L008` cross-root shadowing, `L009` unreadable `plan.toml`.

### Changed
- **Breaking: duplicate plan names within one plan root are a hard error** naming both files, instead of one silently overwriting the other.
- **Breaking: plan root precedence is explicit.** `plans_dir` wins, then `extra_plans_dirs` in configured order; previously the winner depended on lexicographic path order.
- **Breaking: output names are held to the plan name rule**, including the 64-character limit.
- **Breaking: folios live in plan repositories (ADR-0067).** A folio is `<root>/folios/<name>.toml` in any plan root and resolves with plan root precedence; `general.folios_dir` and `wright launch --folios` are removed. Folio names follow the plan-name rule and must match their file. `wright launch` mirrors all active folios into the target repository. New lint checks: `L010` stray entry in `folios/`, `L011` unparseable folio, name mismatch, or unknown plan; `L008` also reports shadowed folios.
- **Breaking: configuration is strict.** Every section rejects unknown keys (including the removed `folios_dir` and the old `components_dir` alias of `parts_dir`).
- **Breaking: environment overrides are `WRIGHT_<SECTION>__<KEY>`.** The old single-underscore mapping split keys such as `forge_dir`, so `WRIGHT_BUILD_FORGE_DIR` failed every command and `WRIGHT_GENERAL_PLANS_DIR` was silently ignored; unrelated variables like `WRIGHT_LOG` leaked in as config keys.
- **Breaking: `plans_dir` defaults to `/var/lib/wright/repo`** (was `/var/lib/wright/plans`), a repository root holding `repo.toml` and the `plans/` shard tree. Move an existing tree or set `plans_dir` explicitly.
- **`wright launch` mirrors plans as a `sharded-v1` repository** at `<root>/var/lib/wright/repo`, honoring root precedence. It previously copied only plan directories directly under each root (none for a nested or sharded tree), and a later root's copy overwrote an earlier one.
- **`wright list` collapses single same-named outputs.** A plan whose only deployed output shares its name is listed as `plan` (e.g. `procps-ng`); multi-output plans and differently named outputs stay `plan:output`. `--json` always emits the full `plan:output` target.
- **Plan discovery skips hidden directories** (`.git`, editor state) in every root.
- **`wright lint` with no targets lints every indexed plan** (it previously linted nothing), and error-level diagnostics now fail the lint.
- **Breaking (library): `PlanIndex` is root-aware.** `path_for`/`entry_for` return `Result<Option<_>>`; bulk views move to `PlanIndex::catalog()`; `from_entries` and `discover_plan_paths` are removed.

### Fixed
- **`wright launch --plans <DIR>` builds from that repository.** The override previously affected only mirroring and folio lookup; plans present only in `<DIR>` failed with "Target not found".
- **Bare dependency references to another plan's output** no longer produce a false "not in the plan index" lint warning.

## [5.8.10] - 2026-11-27

### Changed
- **Pruned auxiliary repository tooling files.** Removed `Containerfile`, `deny.toml`, `.docgov.yml`/`.docgov.lock`, and the standalone `fuzz/` harness, and dropped unused `bubblewrap` from CI/nightly apt packages.
- **Root-level Markdown governance respects `.gitignore`.** `tests/doc_governance.rs` and `docs/dev/standards/taxonomy.md` now ignore gitignored root-level `*.md` files dynamically instead of maintaining a hardcoded list of local agent files.

## [5.8.9] - 2026-11-27

### Security
- **Cleared `RUSTSEC-2026-0592` (`url` 2.5.8 -> 2.5.9).** Updated `url` (and `form_urlencoded` 1.2.3) in the workspace and fuzz lockfiles to fix the unbounded recursion stack overflow in `Url::origin()` on nested `blob:` URLs.

### Changed
- **Minimum supported Rust version is 1.89.** Updated `[workspace.package].rust-version` from `1.88` to `1.89` to match the actual MSRV required by `rusqlite 0.41.1`, and verified compilation on `rustc 1.89.0`.
- **Documented `[build].inhibit_abi_rebuild`** in `wright.toml.example` and `docs/reference/configuration.md`.

### Fixed
- **Declared `[[output]].backup` config files are preserved across upgrades, forced redeploys, reinstalls, and registry rebuilds.**
  - `upgrade_part` no longer moves overlapping declared config files into the rollback backup store before deployment, which previously caused `copy_entries_to_root` to miss the live file and overwrite user configuration instead of writing `<path>.wnew`.
  - `deploy_part` now passes declared `backup` paths into `copy_entries_to_root`, preserving pre-existing config files on reinstall after removal, forced redeploy, or cross-package shared config paths without triggering file diversion.
  - Replacing an existing `<path>.wnew` during repeated upgrades now journals the prior `.wnew` through `FsTransaction` so a failed upgrade rolls back both the live config and the previous `.wnew`.
  - `wright doctor --reindex` (`rebuild_registry`) now restores `is_config` from each archive's `.PARTINFO` `[backup]` section instead of resetting every file to `is_config = 0`, so subsequent removals and upgrades continue protecting user config files.
  - Emits a warning on both `deploy.config_preserved` and `upgrade.config_preserved` naming the preserved path and its `.wnew` sibling.
- **Regular files replacing an existing symlink now journal symlink replacement** in `copy_entries_to_root` so a rolled-back deploy or upgrade restores the original symlink target.
- **Validated `[[output]].backup` paths at manifest parse time.** `PlanManifest::validate` rejects non-absolute, trailing-slash, empty-segment, `.`, or `..` backup paths; `collect_file_entries` also normalizes leading slashes defensively for previously sealed archives.
- **Fixed musl libc portability.** Replaced glibc-only `libc::__rlimit_resource_t` in `wright-sandbox/src/resources.rs` with a target-aware alias (`libc::c_int` on non-GNU targets) and typed `FICLONE` as `libc::Ioctl` in `wright-actions/src/foundry/layers.rs` so release builds compile cleanly on musl/Alpine.
- **Stale man pages are pruned on rebuild.** `build.rs` clears obsolete `wright*.1` man pages under `target/man/` before regenerating the current CLI set.

## [5.8.8] - 2026-11-18

### Added
- **`wright upgrade --no-rdeps`, and `-r/--rdeps [DOMAIN]` for explicit reverse expansion (ADR-0065).** `upgrade` keeps rebuilding `link_deps` consumers by default; `--no-rdeps` upgrades only the requested targets and their forward dependencies, for operators who accept that downstream consumers stay stale until the next run. `--no-rdeps` conflicts with `--rdeps`, `--rdeps-depth`, and `--no-inhibit-rebuild`.
- **System closure and image output (ADR-0064).** `launch` now roots the
  registry, resolution, and hook state correctly; folios may declare a
  `[boot]` contract; hooks gain a target-context `finalize` stage with
  timeouts and completion markers; `--exact`/`--prune` make a folio a
  closed-world definition; launch writes `var/lib/wright/system.toml`; and
  `wright image` packages a launched root as squashfs or a hybrid BIOS/UEFI
  ISO with a SHA-256 image manifest. Images are local recovery artifacts, not
  a distribution channel.
- **Install-route column in `Resolving dependencies` (ADR-0062).** Each row now reports `cached` or `source` before the confirmation prompt, so a warm transaction is distinguishable from a cold one without starting execution. `cached` means every output part for the plan's closure fingerprint already resolves in the CAS (`restore -> deploy`); `source` means the plan will be fetched, built, and sealed (`fetch -> build -> seal -> deploy`), including volatile sources and `--force` / `--no-cache`. Closure fingerprints are resolved before the table renders and reused by the execution phase.
- **`wright list [TARGET]` accepts the universal plan/output identifier (ADR-0063).** `wright list networkmanager` lists every deployed output of the plan and `wright list networkmanager:libnm` lists one output, narrowing the rows before `--plan-only`/`--part-only`/`--json` projection. A target and `-f/--filter` intersect.
- **Multi-part removal is previewed and confirmed.** `wright remove` prints the exact part set when a target expands, and an interactive terminal asks `Remove N parts? [y/N]` (default no). `-y/--yes` skips the prompt; non-interactive stdin proceeds without one.

### Changed
- **`install` and `upgrade` no longer cross into each other's domain (ADR-0065).** `wright install` deploys missing plans and rejects a target that is already installed and outdated, pointing at `wright upgrade <targets>` instead of silently upgrading without its reverse dependencies. `wright install` no longer accepts `--rdeps`, `--rdeps-depth`, `--no-inhibit-rebuild`, or `--match`; those reverse-dependency and match-policy workflows now live on `wright upgrade` and `wright resolve`. Scripts that relied on `wright install <pkg> --rdeps` must move to `wright upgrade <pkg> --rdeps`, and `wright install <outdated-pkg>` must become `wright upgrade <outdated-pkg>`.
- **`launch` validates its target and reports bootability honestly.** `--root`
  must be a mount point by default (`--allow-directory` for staging), a
  non-empty non-Wright directory needs `--allow-nonempty`, and declared boot
  artifacts must exist. `provide` remains a dependency assertion and never
  claims to provision files.
- **Hooks are convergent by default.** A successful hook is keyed by its
  script and system identity and skipped on a converged rerun; `--force`
  replays it and `once = false` opts out.
- **A bare name that is also one of its plan's outputs resolves to the plan when the plan deploys multiple outputs (ADR-0063).** `wright remove networkmanager` now removes every output of plan `networkmanager`, matching `wright install networkmanager`; `networkmanager:libnm` still selects one output. Single-output plans keep their existing output-level resolution and JSON shape. A bare name shared with a *different* plan's output remains ambiguous.

### Fixed
- **`launch` no longer reads the host registry when populating a target.**
  Resolution takes an explicit database path, opens it read-only, and uses an
  empty in-memory registry when the target has no database. A host `provide`
  or installed plan can no longer make launch skip a target plan and report
  success.
- **`--dry-run` no longer creates a target or host database.** Mutating system
  commands run crash recovery only when they are not dry runs, and resolution
  never creates or migrates state.
- **`doctor --root` now uses the target's plans and parts**, not the host's.
- **Target-context hooks have a bounded runtime and a clean mount namespace.**
  A hung bootloader or initramfs hook no longer hangs launch forever.
- **Diagnostic key columns no longer collapse under colour.** Labels pad to 10 columns before ANSI styling, so `--color=always` and interactive terminals render `help      …` instead of `helpsee …`.
- **Actionable diagnostic rows are never truncated.** `location`, `expected`, `actual`, `log`, and `help` rows survive terminal-width truncation, and over-long values wrap with a hanging indent under the value column. Ambiguity errors use a short headline with the competing names in a note and the exact absolute forms in `help`.
- **`ResolvedBuildSet` member order is deterministic.** The member list is sorted after set expansion, so resolution order no longer varies between runs.
- **Dependency blockers and unsupported upgrade targets point at the next action.** `remove` puts the blocker list in a note and `--recursive`/`--force` in `help`; `upgrade` puts `wright install <plan>` in `help`.
- **`wright list <unknown>` suggests `wright list`.** The not-found error now carries a discovery hint.

## [5.8.7] - 2026-11-15

### Added
- **Three-phase pipeline viewport (`Resolving dependencies`, `Executing`, `Summary`) (ADR-0061).** `wright install`, `wright upgrade`, and `wright build` now present a structured three-phase workflow:
  - **`Resolving dependencies`** groups plans into `Targets`, `Dependencies`, and `Dependents` in DFS topological order, displays causal provenance (`from <chain>`, `links <chain>`, `inlined into <parent>`, `forced`), truncates deep hop chains beyond 3 hops (`a -> b -> ... -> z`), and uses ellipsis version transitions (`22.1.2-1 -> ...3-1`).
  - **Interactive confirmation** (`Proceed with installation? [Y/n]`) erases itself in place (`CSI 1A\r\x1b[2K`) upon confirmation so the terminal transitions directly from `Resolving dependencies` to `Executing`. `wright upgrade` also gains `-y, --yes`.
  - **`Executing`** renders a multi-line 20Hz ANSI viewport with horizontal pipeline nodes (`fetch -> build -> seal -> deploy`), active 1-line vertical sub-stage drill-downs aligned at Column 2 (`compile 14.2s  [142/210] Building CXX object ...`), cross-wave background source pre-fetching, and wave watermark graduation into scrollback (`built <t>`, `cached`, `reused (ABI match)`).
  - **`Summary`** reports final outcome counts (`built`, `cached`, `reused`, `failed`, `blocked`) and total wall-clock elapsed time.

### Changed
- **Gutterless diagnostics (ADR-0061, superseding ADR-0059).** Inline viewport failure drill-downs and standalone `error:` blocks now use pure 0/2/4-space indentation and 2-column key-value labels (`location`, `expected`, `actual`, `log`, `help`) without `─`, `│`, `::`, `-->`, `|`, or `=` gutter symbols, keeping build log tails and file paths cleanly copy-pasteable.

## [5.8.6] - 2026-11-10

### Added
- **Fine-grained consumer ABI intersection and GNU symbol versioning (ADR-0058).** ELF ABI extraction preserves default and compatibility symbol versions; missing exports are intersected with each reverse dependent's imported symbols, so only consumers that actually use a removed symbol are rebuilt. The pre-update ABI snapshot now records imported symbols as well as exported libraries.
- **`--color=auto|always|never` global option.** `auto` (default) colours only when stderr is a TTY and `NO_COLOR` is unset; `always` forces ANSI; `never` emits no colour escapes.
- **Interactive transaction confirmation for `install`.** The resolved package table is printed before the build flow; a TTY prompts `:: Proceed with installation? [Y/n]`. `--yes` (or non-TTY stdin) skips the prompt.
- **Block diagnostic panels.** Failures now render `error:` / `-->` / `|` / `=` / `help:` blocks, embedding the last 20 lines of a failed build stage's log. Integrity failures carry typed `location`, `expected`, and `actual` fields (ADR-0059).
- **Typed diagnostics and one fatal-error boundary (ADR-0060).** `wright-model::diagnostic::Diagnostic` carries headline, location, notes, log path, and help as data; `util::diagnostic::report_fatal_error` is the only fatal CLI renderer. Bootstrap config errors, Clap syntax errors, panics, and isolation-helper failures now adapt into the same block. String parsing of `path:` / `(see log:)` metadata is removed. The full ANSI-free block is also recorded in the daily log as `command.diagnostic`, including per-task log tails for multi-failure batches.
- **Supply-chain policy gate.** `deny.toml` defines the advisory, license, wildcard, and registry policy, and CI runs `cargo deny check` as a required job. The lockfile is updated to clear current RustSec advisories, including the `zip`, `zstd`, `gix`, `h2`, `rustls`, and SQLite dependencies.

### Changed
- **Terminal output uses one aggregate progress row.** Concurrent spans are summarized as `target(stage)` labels on a single bottom line with `completed/total` counts. The row is width-checked, truncated with `...`, throttled to 20 FPS, and disabled entirely on non-TTY stderr (ADR-0059).
- **Status-word colours are phase-specific.** Preparation, network, verification, and removal verbs are bold cyan; build progression and success are bold green; `Failed`/`Aborted` are bold red. Only the 12-column status word (or diagnostic symbols) is coloured.
- **Status bodies are width-safe.** Local paths shorten to `~/…` or cwd-relative form; over-long lines truncate with `...`; verbose wrapping uses a 13-space hanging indent.
- **Human-readable dry-run and lifecycle messages move to stderr.** stdout remains reserved for machine-readable query output and pipeline data.
- **Non-terminal findings are warnings.** Per-check `check`/`doctor` failures, owner lookups, and timeout notices no longer emit a second `error:` line before the fatal block. `report_task_failure` remains the only intentional one-line error while batch siblings are still running.
- **Removed the unused `cli_error!` / `cli_failed!` / `cli_aborted!` macros.** Fatal errors are returned through `WrightError::diagnostic`; non-terminal findings use `cli_warn!`.
- **External text is terminal-safe.** Status bodies and diagnostic fields strip ANSI escapes and C0 control characters before rendering; log tails are sanitized as well.
- **Graceful cancellation exits 130.** The first SIGINT/SIGTERM rolls back active work and exits with the conventional interrupt status; a second signal force-quits. Cancellation does not render a fatal diagnostic block.
- **Minimum supported Rust version is 1.88.** The workspace declares `rust-version = "1.88"`, required by `edition = "2024"` and the updated `zip` dependency.

## [5.8.5] - 2026-10-27

### Added
- **Cold builds are now transactional and distinguish verified inputs from caches (ADR-0057).**
  - `--no-cache` on `build`, `install`, and `upgrade` stages the purge under hidden `.wright-purge-*` directories, journals it at `<db parent>/purge/`, and commits it. A crash or I/O failure restores the cache or finalizes the purge; a half-purged cache is no longer representable (`[INV-COLD-05]`).
  - The CAS is invalidated before the source cache, so no intermediate state can let an old artifact answer for new source bytes (`[INV-COLD-03]`).
  - A pinned `http` source whose cached bytes still match its declared `sha256` is an input, not a cache: it is kept and reused. Git named-ref snapshots, `SKIP` entries, local cache copies, and all CAS entries are discarded (`[INV-COLD-04]`).
  - Byte reports are inode-aware reclaimed bytes, excluding data still live in `parts_dir` (`[INV-COLD-06]`).
  - Storage layouts where a cache root overlaps the inventory, registry, ledger, logs, forge workspace, or the other cache root are rejected at config load (`[INV-COLD-08]`).
  - `wright launch` gains `--no-cache` for the target root; host caches are untouched.
  - A fixed lock hierarchy (`wright` → `build` → `db`) now covers `launch` and mutating `doctor` paths; cache deletions in `clean --sources/--store` use the same purge transaction (`[INV-COLD-07]`).
  - `wright build --no-cache --dry-run` reports the exact purge set and reclaimed bytes and resolves the real execution plan; `install`/`upgrade` preview the same set.
  - `--force` and `--fresh` keep their existing meanings.

### Breaking
- **Overlapping storage layouts are rejected at startup (ADR-0057).** A layout where `source_dir`/`store_dir` contains or is contained by `parts_dir`, the database, the ledger, logs, the forge workspace, another cache root, the plan tree, or executors is now a configuration error instead of a latent deletion hazard.
- **`--no-cache` keeps verified pinned `http` inputs.** A cached file whose bytes match its declared `sha256` is reused rather than re-downloaded; unverifiable sources are still discarded. The mode is a trust boundary, not "always re-download".
- **`launch` target lock directory is `var/lib/wright/locks/`** (plural), matching the lock implementation and the generated target config.

### Fixed
- **Plan drift and plan selection now cover the whole plan, not just `plan.toml` (ADR-0055).**
  - `[[sources]] type = "local"` files are recorded in part provenance (`.PARTINFO` `[provenance] source_checksums`) as `<path> sha256=<sum>`, using the exact source-hashing code that produces the build identity, so the audit ledger and the cache keys can never disagree about a plan's inputs.
  - `wright upgrade` no longer reports "already up to date" when the only change is a file bundled beside `plan.toml`: selection compares the recorded source provenance against the plan on disk, and `--force` is no longer required to converge such a plan (`[INV-DRIFT-02]`).
  - `wright doctor` reports the same drift, with a line that distinguishes it from a `plan.toml` change, so the ledger explains *what* changed rather than only *that* something did.
  - Absent, unparseable, or pre-ADR-0055 provenance (a `local` line with no address) falls back to checksum-only behaviour instead of being guessed at in either direction (`[INV-DRIFT-03]`).
  - `PlanManifest::plan_dir` records the directory a manifest was loaded from; plan-relative inputs resolve against it rather than the process working directory (`[INV-DRIFT-04]`).

- **Local plan sources are now content-addressed, closing a silent stale-deploy defect (ADR-0054).**
  - `[[sources]] type = "local"` files are identified by the SHA-256 of their bytes. Previously only the declared path string was hashed, so editing a local source — a systemd unit, a config, a patch — changed no cache key in the system.
  - The defect composed across three independent layers: the `.charge_prepared` marker reused the previously extracted `source/` tree, the build key resolved the previous `.part` from the CAS, and the forge stage hash chain (rooted in a constant) reported every stage as up-to-date. `wright upgrade` therefore printed a complete `Building → Staging → Sealing → Deploying → Finished` ceremony and redeployed the stale artefact (`[INV-SRC-01]`, `[INV-SRC-02]`).
  - The new `SourceDigest` is the single source-derived input to every cache key: charge stores it, the build key hashes it, and it seeds the forge checkpoint chain, so a change to any source invalidates the source tree, the CAS entry, and every stage (`[INV-SRC-03]`, `[INV-SRC-05]`).
  - Sources whose content cannot be known before fetching (`git_metadata = true`, or an `http` `SKIP` source not yet cached) make a plan *volatile*: charge always re-materializes, no checkpoint is honoured, and the CAS is neither read nor written. A plan whose inputs are not content-addressable gets no reuse rather than a guessed key (`[INV-SRC-04]`).
  - Missing, unreadable, non-regular, or plan-directory-escaping local sources now abort the build with a diagnostic naming the path instead of being silently ignored (`[INV-SRC-06]`).

### Changed
- The obsolete `ForgeContext.build_key` field — computed on every build and read by no code — is removed.

## [5.8.4] - 2026-10-01

### Added
- **Payload Permission Canonicalization, Deployment Healing, and Triple-Defense Umask Immunity (ADR-0053).**
  - Establishes a triple-defense permission architecture across the package build, seal, and deploy pipelines.
  - Resets process umask to `0022` in sandbox PID 1, direct execution, and deploy hook child processes before command execution (`[INV-PERM-04]`).
  - Canonicalizes package archive (`.tar.zst`) permissions during sealing: directories are guaranteed `0755` (preserving setgid/sticky bits), executable binaries `0755`, and non-executable data files `0644` with unwanted group/other write bits stripped (`[INV-PERM-05]`).
  - Enforces `0755` directory permissions during transactional deployment to target rootfs, preventing ambient `sudo umask 0077` contamination and automatically self-healing previously deployed `0700` directories (`[INV-PERM-06]`).
  - Ensures plan authors are never burdened with manual `chmod` workarounds for standard packaging stages (`[INV-PERM-07]`).

## [5.8.3] - 2026-10-01

### Changed
- **Compilation Pipeline Optimization and Dependency Slimming (ADR-0052).**
  - Configures modern linker (`mold`) support in `.cargo/config.toml` for `x86_64-unknown-linux-gnu` with automatic fallback, reducing debug binary link latency.
  - Tunes development and test profiles (`debug = 1`, `split-debuginfo = "unpacked"`), reducing the debug binary size by >57% while retaining stack backtrace line numbers.
  - Prunes `crates/wright-part` `zip` dependencies by disabling default features, shedding redundant cryptographic and compression algorithms (`aes`, `hmac`, `lzma-rs`, `zopfli`, etc.).
  - Slims `tokio` feature flags across workspace crates to only required submodules (`rt-multi-thread`, `macros`, `net`, etc.).

## [5.8.2] - 2026-10-01

### Added
- **Directory Topology Preservation across Stage Layers (ADR-0051).**
  - Promotes directories to first-class filesystem entities across the entire foundry lifecycle (`LayerManager`).
  - Empty directories generated during early build stages (such as GNU Autotools or CMake creating `lib/deps` during `./configure`) are faithfully harvested into stage layers and preserved across stage boundaries without requiring `.keep` workarounds or plan script modifications (`[INV-LAYER-01]`, `[INV-LAYER-02]`).
  - Empty directories in staging outputs are fully preserved during part slicing (`Mold::slice` / `hard_link_all`).
  - Implements directory deletion tombstone tracking in `deletions.txt` to mirror directory removals into the merged base (`[INV-LAYER-03]`).
- **Diagnostic Artifact Accessibility and Umask Immunity (ADR-0050).**
  - Enforces deterministic, umask-immune permission sanitization across the forge workspace and logging subsystem.
  - Per-stage build logs (`logs/*.log`, `slice-errors.log`) and daily diagnostic logs (`wright.log.YYYY-MM-DD`) are guaranteed to be world-readable (`0644`), and their parent directories world-traversable (`0755`), even when builds are triggered under strict umasks (such as `sudo`'s `0077`) (`[INV-PERM-01]`, `[INV-PERM-03]`).
  - Isolation scratch directories (`.wright-isolation/`) remain strictly isolated (`0700`) (`[INV-PERM-02]`).

## [5.8.1] - 2026-09-27

### Added
- **Automated stale output retirement during plan upgrades (ADR-0049).**
  - When a plan upgrades to a newer revision with an altered outputs structure (such as dropping, consolidating, or replacing sub-outputs via `replaces`), Wright now automatically and cleanly retires the stale outputs (removing their installed files and unregistering database rows transactionally) before deploying the new revision.
  - Eliminates administrative deadlock during rolling upgrades while strictly preserving plan revision consistency for active outputs.

### Fixed
- **Unconditional dependency blocking in `wright remove -f` (ADR-0049).**
  - `plan_removal` now honors the `force` flag during dependency closure validation, allowing operators to decisively force-remove packages despite downstream dependents without getting stuck in removal deadlocks.
- **Cross-device (`EXDEV`) symlink transactional backup failure (ADR-0049).**
  - `move_path` in `FsTransaction` now detects symbolic links via `symlink_metadata` on cross-device boundary transitions, using `read_link + symlink` instead of dereferencing `fs::copy`. Fixes `ENOENT (os error 2)` crashes when backing up dangling symlinks whose targets were displaced.

## [5.8.0] - 2026-09-27

### Added
- **Action Graph Scheduler and Dual-DAG Execution Engine (ADR-0048).**
  - Introduces `wright-scheduler` crate with `ActionGraph`, point-to-point `ActionPlanner`, and asynchronous event-driven `ActionScheduler`.
  - Replaces coarse wave-by-wave barriers with fine-grained point-to-point dependency edges (`Deploy(A) -> Build(B)`), achieving true pipelined concurrency across packages.
  - Formulates the "Three Trees" physical transformation model (Source Tree, Staging Tree, Live Root Tree) and 9 canonical typed action atoms (`Lint`, `Fetch`, `Build`, `RestoreCache`, `Seal`, `VerifyAbi`, `Deploy`, `CommitRegistry`, `Rollback`).
- **Domain-Centric Storage Architecture (ADR-0048).**
  - Dismantles monolithic `wright-state` into focused domain crates:
    - `wright-registry`: SQLite installed package index and delivery recovery (`InstalledDb`, `RegistryQuery`).
    - `wright-cache`: Zero-second build artifact reuse cache (`BuildCache`), eliminating low-level `CAS` jargon.
    - `wright-ledger`: Immutable append-only audit records and plan snapshots.
    - `wright-lock`: Advisory cross-process file locks.
- **Physical Workspace Boundary Modularization (ADR-0048).**
  - Dismantles monolithic `wright-engine` into `wright-actions`, `wright-resolve`, `wright-sandbox`, and `wright-config`.
  - Establishes strict 5-layer onion architecture enforced at compile time.

### Fixed
- **Explicit upgrade targets validation in `wright upgrade`.**
  - Rejects uninstalled explicit targets with actionable error (`plan '<target>' is not installed (use 'wright install <target>' to deploy it)`), fixing misleading `specified plans are already up to date` when upgrading an unmanaged package.
  - Rejects missing targets with `Target not found: <target>` instead of silently ignoring them.

### Changed
- **Aggregated file diversion reporting in transaction engine.**
  - Replaces per-file `File diverted` warning spam with context-rich, aggregated notifications grouped deterministically by owner (`Diverted N files from '<owner>' to '<part>' (e.g. <sample>)`).
  - Preserves full fine-grained file-level diversion auditing in structured debug trace logs (`/var/log/wright/`).

## [5.7.1] - 2026-09-27

### Added
- **Deterministic ELF ABI extraction and circuit-breaker reverse rebuild inhibition (ADR-0045).**
  - Parses dynamic ELF sections (`SONAME`, `DT_NEEDED`, exported symbols and versions) using `goblin` to compute canonical SHA-256 ABI fingerprints.
  - Automatically serializes and embeds `.ABIINFO` inside sealed `.wright.tar.zst` part archives during package staging.
  - Performs ground-truth ABI diffing during upgrade execution. When physical ABI compatibility is mathematically proven (identical or backward-compatible superset), reverse rebuilds of dependent packages (`link_deps`) are safely inhibited, eliminating mass rebuild cascades.
  - Supports `--inhibit-rebuild` and `--no-inhibit-rebuild` CLI overrides on `wright install` and `wright upgrade`.
- **Scoped dependency resolution and update containment (ADR-0046).**
  - Decouples explicit target matching policies from forward dependency expansion policies in `ResolveOptions`. Targeted commands default dependency policy to missing dependencies only, strictly bounding change locality and preventing unintended cascading upgrades.
  - Adds `--upgrade-deps` CLI option to `wright install` and `wright upgrade` to explicitly allow forward dependency upgrades when requested.
  - Adds `strict_containment` engine configuration toggle in `wright.toml`.

## [5.7.0] - 2026-09-23

### Added
- **New `wright storage` command reporting disk usage for every location Wright owns (ADR-0043).** A read-only table of byte size, file count, and reclamation rule for build workspaces, part archives, the CAS store, the source cache, command logs, the audit ledger, and the database file plus its WAL sidecar, plus the deployed footprint recorded in the registry (the "computed on demand" figure migration V6 promised when it dropped `parts.install_size`). The registry is read best-effort: when it cannot be opened the filesystem rows still print and the deployed-footprint row is omitted with a warning. `--json` for machine output.
- **Unified health inspection, drift audit, and registry repair in `wright doctor` (ADR-0043).**
  - `--drift` (visible alias `--audit`) walks the managed FHS scope to report unowned live-root drift without deletion, whitelisting tool-generated configuration artifacts (`.wnew`, `.worig`).
  - `--repair` rebuilds the registry index from archives in `parts_dir` (optionally `--from-store`) in one atomic transaction, eliminating implementation-level `db` commands.
  - `--restore <BACKUP>` replaces the database from a snapshot, validating SQLite headers and removing stale WAL sidecars.
  - `--snapshot [PATH]` creates a consistent standalone `VACUUM INTO` backup.
- **`wright clean` gains `--store`, `--sources`, and `--ledger` (ADR-0043).** `--store` removes CAS entries whose inode is shared with no part archive — reporting bytes *actually* reclaimed, since a hard-linked entry frees nothing; `--sources` removes cached sources (optionally `--older-than-days N`); `--ledger` rotates per-plan build records and snapshots (`--keep-builds`, `--keep-snapshots`). Every dry run now prints a byte total.
- **The database is snapshotted automatically before any pending schema migration (ADR-0043).** A `VACUUM INTO` copy is written to `<db>.pre-migrate-v<from>-to-v<to>.bak` (three most recent retained) and named in the migration-failure error, so a destructive update costs a restore instead of a system.

### Changed
- **Read-class commands are now genuinely read-only (ADR-0044).** `list`, `files`, `owner`, `check`, `doctor`, `history`, `plan`, `graph`, `storage`, and `lint` open the installed-state database through a new `ReadOnlyDb` type that cannot write: no database or directory is created, no migrations run, no crash recovery runs, and no process lock is taken. Reads rely on SQLite WAL snapshot isolation and no longer wait on a writer.
- **`wright doctor` degrades instead of failing when the registry is unreadable (ADR-0043).** The archive-closure scan still runs, registry-dependent checks are reported as skipped, and the command exits non-zero with a pointer to `wright doctor --repair` or `wright doctor --restore`.
- **Integrity checking now includes `PRAGMA foreign_key_check` alongside `PRAGMA integrity_check`**, catching the referential damage a partially-applied migration leaves behind.

### Removed
- **`wright prune` is removed.** The deprecated hidden alias for `clean --stale`, kept for one release by ADR-0040, is gone; use `wright clean --stale`.
- **The `--parts` alias for `clean --archives` and the `--clean` alias for `install`/`upgrade`/`launch --fresh` are removed.** Use the canonical spellings.
- **Removed top-level `wright db`, `wright audit`, and `wright usage` commands.** Replaced by clean domain abstractions: `wright storage` for disk measurement, and `wright doctor` (`--drift`, `--repair`, `--restore`, `--snapshot`) for health, drift, and recovery.

### Breaking
- **Read-class commands no longer create the database implicitly.** `wright list` (and every other Read command) against a missing database now fails with a clear error instead of materializing one; run an install (or `wright doctor --snapshot`) first. A Read command against a schema older than the binary also fails, naming the command that migrates it.
- **Crash recovery now runs only on System-class commands.** A crashed delivery stays visible to `wright history` until the next `install`/`upgrade`/`remove`/`merge`/`provide`/`launch` command settles it (ADR-0044).

## [5.6.2] - 2026-09-17

### Changed
- **Replaced `sqlx` with `rusqlite` via a Single-Writer Actor and Concurrent Readers architecture (ADR-0042).** `crates/wright-state` now operates a dedicated background OS thread (`wright-db-writer`) holding the exclusive SQLite writer connection, eliminating write lock contention and `SQLITE_BUSY` errors entirely by serializing write transactions in memory via a Tokio MPSC channel with panic isolation (`catch_unwind`). Concurrent read operations execute without queuing behind writes via snapshot-isolated read-only SQLite connections (`PRAGMA query_only = ON`) bounded by a semaphore.
- **Calibrated hardware-conscious zero-churn WAL configuration.** SQLite connections now configure 16MB WAL ring-buffer recycling (`PRAGMA journal_size_limit = 16777216`), RAM-backed temporary tables and sorting (`PRAGMA temp_store = MEMORY`), and smoothed checkpoints (`PRAGMA wal_autocheckpoint = 1000`), protecting SSD lifespan and preventing filesystem inode thrashing during high-volume package deployments.
- **Native SQLite schema migration tracking via `PRAGMA user_version`.** Schema versions (001 through 020) are compiled into the binary as an immutable sequence. Pending migrations run inside an immediate transaction and stamp `PRAGMA user_version`, seamlessly upgrading legacy databases from their existing metadata without creating legacy tables on new installations.

## [5.6.1] - 2026-08-30

### Changed
- **Streamlined workflow timing output: terminal output is kept clean while full telemetry is persisted to daily log files.** The end-of-run `Timing:` block is no longer printed to stdout/stderr (on success or failure), keeping human CLI interaction clean and avoiding clutter in multi-project batch builds. Full step timing and telemetry are recorded directly in the persistent daily log files as structured `workflow.timing` events.
- **Package install and upgrade hook stderr output is recorded at INFO level** in the file log instead of triggering CLI warning counts for routine hook output (e.g. from `ldconfig`).

## [5.6.0] - 2026-08-14

### Added
- **New `wright graph` command showing the relationship graph across every discovered plan, deployed or not.** Each plan node carries a state (`installed`, `outdated`, `missing`; names outside the plan set appear as `external`) and each edge a dependency domain (`build`, `link`, `runtime`). The default output is a terminal adjacency list; `wright graph --web` instead serves an interactive read-only page from a loopback-only HTTP server (`--port`, default 8642, `0` for a random port; `--no-open` to skip launching the browser) with domain/state filters, search, and a per-plan detail panel, plus a machine-readable `/api/graph` JSON endpoint rebuilt per request.
- **Git sources gain a `submodules = true` flag for projects that vendor git submodules.** Declared on a `[[sources]]` git entry, it switches fetching to a full clone followed by `git submodule update --init --recursive`, and the result is snapshotted into the source cache with `.git` excluded and the flag mixed into the snapshot cache key, keeping builds reproducible and offline-capable.

### Changed
- **The `Cascading` reports in `wright remove` and `wright upgrade` render as aligned multi-line blocks.** The verb header carries the counts and each per-trigger row aligns under the message column via the continuation indent the `Timing` report uses, replacing single long comma-joined lines.
- **The native sandbox bind-mounts the host's `/opt` read-only when it exists and the new root lacks one**, mirroring the `/usr` bind, so plans relying on toolchain payloads under `/opt` build without extra configuration.

### Fixed
- **`git submodule update` output no longer tears the live `Submodules` spinner row.** The command inherited the terminal, so git's raw `Submodule '…' registered for path '…'` / `Cloning into …` chatter wrote straight past the progress display. Its stdout/stderr are now piped and forwarded line-by-line as structured `git.submodule` events (file log only, like other non-verb INFO events), leaving the spinner intact; on failure the error message carries the stderr tail (last 10 lines) instead of a bare exit code.

## [5.5.5] - 2026-08-14

### Added
- **Parts now carry a `.BUILDINFO` archive member recording the sealing host's platform (ADR-0041).** The TOML member sits beside `.PLANSRC` and records `hostname`, `os`, `kernel`, `arch`, `cpu_model`, `cpu_cores`, `memory_bytes`, and the full `cpu_flags` — the facts needed to diagnose a part that installs cleanly but fails to run (microarchitecture mismatch, stale kernel, wrong build host). Inspect with `tar -xOf <part>.wright.tar.zst .BUILDINFO`. Like `.PLANSRC` it is metadata, not payload: excluded from `.FILELIST` and deploy-time file collection, and optional by contract on old archives.
- **Every build attempt now appends a cost record to the per-plan ledger at `<ledger_dir>/<plan>/builds.jsonl` (ADR-0041).** One JSON line per forge attempt — success or failure — carrying the plan identity and `plan_checksum`, a host summary, per-step durations (`charge`, each forge stage that ran, `slice`) plus the wall-clock total, cached-source bytes, and staging-tree bytes and file count; failures include the flattened error chain. Partial runs (`--stage`, `--fetch-only`, `--until-stage`) are marked `full: false` so cost estimates can filter them. The file is append-only and survives `clean`/`prune`, so "what will the next upgrade cost?" is answerable from local history with `tail`/`jq` — including the failure rate. Ledger writes are advisory: they warn and drop on failure rather than failing the build.
- **New `general.ledger_dir` config key** (default `/var/lib/wright/ledger`) locating the per-plan audit ledger. A database redirected via `--root`/`--db` keeps its ledger beside itself (`<db dir>/ledger`), mirroring the lock/journal derivation, so target-root audits never mix with the host's.

### Changed
- **Plan-source snapshots moved out of the database into ledger files (ADR-0041, amends ADR-0033).** Deploy/upgrade registration now appends `<ledger_dir>/<plan>/snapshots/<timestamp>-<checksum>.toml` (written only when the checksum changes) instead of inserting into `plan_snapshots`; `wright doctor` drift diffs and `wright plan` read the files, with unchanged behavior. On first open, any existing `plan_snapshots` rows are exported to files — rows whose plan no longer exists land in `_detached/` — and migration V20 then drops the table; a failed export aborts the open rather than lose data. `.PLANSRC` archive members are unaffected.
- **Durations of a minute or more now render as `2m 4s` / `2m 4.6s` instead of `2m04s`.** The shared `util::timing::format_duration` presentation rule is now: under one second → whole milliseconds (`96ms`); under one minute → seconds with one decimal (`1.1s`); one minute or more → minutes plus seconds, keeping the tenths digit only when it is nonzero (`2m 4s`, `2m 14.6s`). This affects every human-facing duration: the `Finished … in …` lines, the end-of-run `Timing` report, and the `lint` / `check` / `doctor` / `remove` summaries. Structured log fields (`total_secs`, `elapsed_secs`) are unchanged.
- **Failure output is now one contiguous block: a single failing task no longer prints its `error:` line twice, and the step-timing table closes the terminal failure report instead of splitting it.** Two refinements to the ADR-0039 failure reporting. First, the immediate `error: task '<name>' failed: <cause>` notice now fires only while batch siblings are still running — the failure that empties a batch is carried by the terminal failure report alone, so single-task failures (the common case) read as one `error:` headline plus its `Caused by:` list. Second, on failure the end-of-run step-timing report is deferred and appended after the `See … for the full trace` hint rather than rendered mid-error; its header no longer repeats a `(failed)` marker (the failed step row keeps its own), and the structured `workflow.timing` event still lands in the daily log file. Success-path output is unchanged.
- **`-c`/`--clean` on `build` and `install` is renamed to `-c`/`--fresh`, and `upgrade` and `launch` gain the same flag (ADR-0040).** The flag wipes the forge workspace before building so the forge starts from scratch; the old spelling read as if deletion were the command's purpose and collided with the standalone `wright clean` command. On `upgrade` and `launch`, `--force` previously implied the wipe; `--fresh` is now the independent spelling and `--force` still implies it. `--clean` keeps working as a hidden alias on all four commands for one release.
- **`wright prune` is merged into `wright clean` and deprecated (ADR-0040).** `clean` now owns all disk reclamation: build workspaces by default, `--archives` (renamed from `--parts`, which read as deleting deployed parts) for every built archive of the named plans, `--stale` for superseded archive versions only, `--logs` for command logs, and `-n`/`--dry-run` to preview the exact removal set. `wright prune` remains as a hidden alias for `wright clean --stale` for one release; unlike the canonical spelling it stays a dry run without `--apply`, matching its historical default. Migration: `prune --apply` → `clean --stale`; note the canonical spelling executes immediately, preview with `-n` first.

## [5.5.4] - 2026-08-14

### Changed
- **Parallel batch failures now settle cargo-style instead of failing fast (ADR-0039).** Tasks within a build/install batch have no inter-dependencies, so a failing task no longer interrupts its siblings: each failure is announced immediately as a one-line `error: task '<name>' failed: <cause>` notice pointing at the stage log, every task runs to completion, and the batch then settles — a single failure keeps the existing terminal failure report unchanged, while multiple failures close with an aggregated `error: N tasks failed in batch i/j` report whose `Caused by:` list enumerates every failed task. A failed batch still blocks the next batch and rolls the delivery transaction back, but the rollback now runs only after no build task is left running. Ctrl-C semantics are unchanged: tasks reaped by the signal handler settle as a single "cancelled by user".

### Fixed
- **`wright install` no longer detaches still-running build tasks when a batchmate fails.** The fail-fast return dropped the remaining `JoinHandle`s, leaving sibling compiles running detached while the process printed its failure report and rolled the delivery transaction back underneath them.
- **Terminal failure reports no longer shred error text into fake `Caused by:` entries.** The report now walks the real `std::error::Error::source()` chain instead of re-splitting Display text on `": "` — context is preserved structurally via `WrightError::context` rather than `format!("…: {e}")` flattening — so messages that themselves contain `": "` (stage `(see log: …)` suffixes, sqlx `(code: N)` details, multi-line TOML diagnostics) always render whole, and legacy string-flattened errors show as a single intact headline.

## [5.5.3] - 2026-08-14

### Added
- **Every install/upgrade run now closes with a per-step timing report, on failure as well as success.** A unified `util::timing` facility times each workflow step (`resolve`, `prepare`, `forge`, `seal`, `deploy`) via RAII guards, so a step that fails or is cancelled still has its duration recorded and is shown with a `(failed)` marker; the report lists each step's total (aggregated as `×N` across dependency batches) plus the run's wall-clock total. It renders as a Cargo-style `Timing` block on the terminal and as a structured `workflow.timing` event in the daily log file. All previous ad-hoc timing was consolidated into this single facility: the per-stage `elapsed_secs` fields on `stage.completed`/`build.completed` events, the `=== Duration ===` footers in per-stage build logs, and the per-phase debug timings in the deploy/upgrade paths are gone (per-pipeline timing can be reintroduced later on top of the new registry).

### Changed
- **Git sources are fetched minimally and cached as tree snapshot tarballs; the bare-repository cache under `sources/git/` is gone (ADR-0038).** Tag/branch pins are shallow-fetched as before, but the fetched tree is now published to `source_dir` as `<repo>-<ref>-<urlhash8>.tar.zst` (no git metadata, zeroed mtimes, atomic rename), and extraction is a plain untar — the extract stage no longer runs git operations for cached sources. Commit-hash pins first attempt a shallow fetch by hash and fall back to a full mirror fetch on servers that refuse it; the mirror is discarded after snapshotting, so the cache no longer grows with upstream history. The shallow-cache staleness detection and re-clone retry machinery is gone: snapshot fetches always start from a fresh temporary clone. Plans whose builds run git commands in the source tree (e.g. `git submodule update --init`) must declare `git_metadata = true` on the source; such sources are cloned into the work directory and bypass the cache.
- **The `depth` field is removed from `git` sources.** Named refs are always fetched shallow (a single commit) and commit-hash refs fall back to a full mirror, so the knob had no observable effect on snapshot contents; builds that need repository history should pin a full commit hash with `git_metadata = true`.
- **The deprecated `provides` field is removed from `[[output]]` entries.** It was parsed but never read at runtime; no plan in the wild declared it. Depend on a concrete `plan:output` and use `replaces` for renames, as before (ADR-0016).

### Fixed
- **Git source extraction no longer fails under sudo with "Failed to update references to their new position to match their remote locations".** A mirror fetch into a non-bare work repository updates `refs/heads/*`, which triggers reflog writes; reflog entries require a committer identity, and there is none in a stripped sudo environment, so the ref transaction aborted after the pack had already been received. Repository-producing clones now fall back to a generic committer when none is configured, and fetch errors report their full source chain instead of the opaque top-level message. Snapshot-cached sources avoid the entire class: their extract path performs no git operations.

## [5.5.2] - 2026-08-13

### Fixed
- **Build stages can rename directories again (fatal `EXDEV` building e.g. any cargo project).** 5.5.0's stage overlays (ADR-0036) put `/build` on OverlayFS, which rejects directory renames near lower-layer directories with `EXDEV`; cargo creates `target/` via exactly such a rename, so `wright build wright` failed at the compile stage. The `redirect_dir` feature that lifts the restriction requires `trusted.overlay.*` xattrs and is therefore unavailable inside the user namespaces wright always mounts in. `/build` is a real directory tree again (ADR-0037): `target/` is populated from the merged `base/` before each stage and the delta is harvested into the stage layer afterwards, as was already the case for unisolated stages. The merged-base bookkeeping, checkpoint resume/rewind semantics, and per-stage layers introduced by ADR-0036 are unchanged, and no per-stage mounts means the mount-leak and stage-transition `EBUSY` classes stay eliminated. The isolation helper wire protocol moves to version 4; stale helpers fail closed.
- **Tree sharing prefers copy-on-write reflinks (btrfs/xfs) over hard links.** A hard-linked working tree couples inodes with `base/` and the stage layers, so an in-place write (`echo >> file`) would silently corrupt the layer record. Reflinked files copy-on-write instead, keeping the modification private to the working tree and visible to the delta harvest. Hard links remain the fallback on filesystems without reflink support, with the pre-existing in-place caveat.

## [5.5.1] - 2026-08-13

### Fixed
- **A broken pipe anywhere in the process can no longer kill wright silently.** Wright previously restored the traditional `SIG_DFL` SIGPIPE disposition process-wide so `wright list | head` would die quietly. The side effect: any write to a dead pipe — e.g. gix writing git protocol to an `ssh` child that had already exited — killed the whole process instantly, mid-operation, with no error and no logs (exit code 141). Wright now keeps Rust's default `SIG_IGN`, so broken-pipe writes surface as ordinary `EPIPE` errors that the owning operation reports like any other I/O failure.
- **Build stages, deploy hooks, and launch hooks exec user code with the default SIGPIPE disposition restored.** `SIG_IGN` is inherited across `execve`; without an explicit reset, shell pipelines inside builds (`tar … | head`) would see `EPIPE` write errors instead of the traditional SIGPIPE death they were written against. The reset covers the raw-fork namespace helper, the direct (`isolation = "none"`) spawn path, and the hook runners.

### Changed
- **Console output is BrokenPipe-safe by construction.** All stdout/stderr printing goes through new `outln!`/`out!`/`errln!` macros (`util::output`): a closed stdout reader (`wright list | head`) exits quietly with code 0 — previously 141 via SIGPIPE death, now the ripgrep/bat convention — and stderr diagnostics are best-effort and never panic. Raw `println!`/`eprintln!` in CLI code are denied workspace-wide via clippy (`print_stdout`/`print_stderr`) so the policy cannot silently regress.

## [5.5.0] - 2026-08-13

### Changed
- **Merged-base stage layering; stage overlays now mount inside the sandbox (ADR-0036).** Each forge stage's delta is still captured in `layers/<NN>-<stage>/`, but after every stage the delta is merged with hard-links into a new `base/` directory under the build root, and the next stage's overlay uses `base/` as its only `lowerdir`. The overlay itself is mounted by the sandbox inside its own mount namespace as `/build`; the parent process never mounts stage overlays. Consequences: crashed or SIGKILLed builds leave no stale mounts in the host mount table; stage transitions no longer depend on kernel overlay teardown timing; resume/rewind deterministically rebuilds `base/` from the surviving layers (tracked by `.base_manifest`). Build roots from older versions are still cleaned of any legacy stale mounts on startup.
- **Unprivileged builds use the real OverlayFS path where user namespaces are available.** Overlay mounts happen inside the user-namespace sandbox, so non-root builds no longer fall back to the slower hard-link pipeline for that reason. Cleanup now tolerates the kernel's mode-000 overlay workdirs (`EACCES` on recursive removal).

### Fixed
- **Fatal `EBUSY` at stage transitions under parallel load (e.g. `wright upgrade all` aborting mid-batch).** The previous topology stacked stage N's `upperdir` inside stage N+1's `lowerdir` while the previous overlay was still dying in the kernel; with `index=on` kernels (`CONFIG_OVERLAY_FS_INDEX=y`) the mount failed with `EBUSY` beyond the retry budget. The merged base is never any overlay's `upperdir`/`workdir`, so the kernel's in-use protection cannot fire, and stage retries mount fresh upper/work dir inodes (`freshen_upper_layer`) instead of racing kernel teardown with sleeps.
- **Stage retries no longer collide with the previous attempt's dying overlay.** Any retry (ETXTBSY or mount `EBUSY`) renames the upper layer aside and hard-links its contents into a fresh directory before remounting, preserving the stage's work while guaranteeing the mount cannot hit the in-use lock.

## [5.4.2] - 2026-08-13

### Fixed
- **Staging output integrity bound to checkpoint.** A hard-crash mid-staging (SIGKILL, OOM, lost terminal) left the checkpoint recording staging as "Completed" while `staging/` was wiped or partially populated with root-owned files. On retry the forge silently returned `Ok` with an empty tree, or the build short-circuit trusted stale leftovers as a complete deliverable — producing parts that deployed zero or partial files. The forge now snapshots `staging/` into a persistent `.staging_cache/` after a successful staging stage and records a content manifest hash in the checkpoint. Resume verifies the manifest before honouring a skip: a match restores `staging/` from cache; a mismatch (missing cache, tampered files) rewinds and re-runs staging.
- **`ensure_clean_dir` failures are now fatal.** Root-owned leftovers or stale overlay mounts that could not be removed previously produced a warn-and-continue, silently poisoning the next build. They now fail loudly with actionable guidance (`--clean` or re-run as root).
- **Empty-staging guard moved up to build time.** A successful forge that produced zero staging output (stale checkpoint, broken install stage) was only caught at seal time (`archive.rs`). The same check now runs at the end of `Foundry::build`, so the build itself fails instead of deferring the error.
- **Build short-circuit requires checkpoint + manifest consistency.** The intra-batch idempotence short-circuit previously trusted bare file existence in `staging/`. It now requires the staging tree's manifest to match the hash recorded in the checkpoint, eliminating false positives from crash-leftover files.

## [5.4.1] - 2026-08-13

### Changed
- **Grouped cascading rdeps in `wright upgrade` output by causal trigger.** Replaced single-line comma-separated rdep lists with Cargo-style 4-space indented causal groups (`via <trigger>`), preserving 12-column action verb alignment while eliminating wall-of-text line wrapping.

## [5.4.0] - 2026-08-13

### Changed
- **`wright list` defaults to canonical `plan:output` target identifiers.** Output lines are now formatted as `plan:output` (e.g. `optics:flux`), ensuring zero-ambiguity outputs suitable for direct grep matching and copy-paste execution into subsequent commands (`wright remove`, `wright files`).
- **Refactored CLI flags for `wright list`.** Replaced `--plans` and `--parts` with `--plan-only` and `--part-only` for explicit namespace projections. Replaced hardcoded `--roots`, `--provided`, and `--orphans` flags with a unified Resource Access Graph (RAG) filter `-f`/`--filter <EXPR>` (e.g. `--filter leaf`, `--filter orphan`, `--filter provided`).

## [5.3.21] - 2026-08-12

### Changed
- **`wright list` groups parts under their plan by default.** The grouped
  view lists plans and parts together and marks their relationship,
  mirroring the plan/output targets accepted by `wright remove`, `wright
  files`, and the other query commands. The new `--plans` and `--parts`
  flags print a flat one-per-line list of a single namespace (the previous
  default output is now `wright list --parts`); `--json` still emits flat
  part records, and `--plans --json` emits plan records.
- **Git source fetching moved from libgit2 to gitoxide (ADR-0035).** All
  git operations now go through the pure-Rust `gix` crate with HTTPS over
  `reqwest` + `rustls`, so OpenSSL, libgit2, and libssh2 leave the build
  entirely (the vendored OpenSSL build alone was ~32s of a clean build).
  Fetch behavior is unchanged: shallow fetches still store the requested
  ref under `refs/wright/`, full fetches still mirror heads and tags, and a
  failed incremental shallow fetch still triggers one automatic cache
  refresh. One behavioral note: `ssh://` git sources now use the system
  `ssh` client (as git itself does); `https://`, `git://`, and local
  sources remain fully self-contained.

## [5.3.20] - 2026-08-12

### Added
- **Plan-source snapshots (ADR-0033).** Sealing a part now embeds the exact
  `plan.toml` text it was built from as a `.PLANSRC` archive member, and
  deploy/upgrade registration persists it into the new `plan_snapshots`
  database table keyed by the plan checksum. The ledger can now answer
  "what produced this part" even after the plan source is edited or
  deleted. `wright doctor` prints a unified diff between the recorded
  snapshot and the current source when it reports plan drift, and the new
  `wright plan <TARGET>` query command prints the recorded source (exact
  bytes; `--json` available). Parts sealed before this change carry no
  snapshot; rebuild and re-deploy to record one. Snapshots are audit data
  only — deploy, resolve, and remove never consult them.
- **Plan-qualified part layout (ADR-0034).** New archives seal to
  `parts_dir/<plan>/`, so two plans declaring the same output name no
  longer overwrite each other's artifacts on identical version tuples.
  Store scans recurse, so legacy flat archives remain readable; archive
  identity always comes from `.PARTINFO`. `wright prune` groups by
  (plan, output), `wright clean --parts` matches archives strictly by
  plan metadata, and `wright merge` resolves the universal plan/output
  identifier — a bare name matching archives of several plans fails with
  the absolute `plan:output` forms to use.
- **`wright check` and `wright history` accept plan/output targets.**
  The optional positional follows the universal identifier: `wright
  check 'llvm:*'` checks every deployed output of a plan, and `wright
  history llvm:clang` filters to one output.
- **`wright lint` validates dependency references and name collisions.**
  A reference to a plan missing from the index warns; a `plan:output`
  reference to an output the plan does not declare is an error and fails
  the lint (this check was documented but never implemented). Lint also
  warns when an output shadows another plan's name or when several plans
  declare the same output name.

### Fixed
- **Namespace-exact dependency resolution (ADR-0034).** A bare
  dependency is satisfied only by deployed outputs of that plan, not by
  any same-named part, and a `plan:output` dep verifies the output
  belongs to the named plan. Name shadowing no longer produces false
  "satisfied" or perpetual "outdated" results, reverse-dependency
  expansion reads the plans table instead of matching plan names against
  part names, and the build graph resolves contested output names
  deterministically with plan identity winning.
- **`wright check` no longer reports spurious broken dependencies** for
  bare references to multi-output plans whose outputs do not carry the
  plan name.
- **Dependency edges normalize to bare output names.** `plan:output`
  runtime deps were stored verbatim and were invisible to removal
  blocking and orphan cascades; migration V19 rewrites existing rows.
- **Plan rows clean up by `plan_id` on part removal.** Removing the last
  output of a multi-output plan now removes its plan row (previously
  leaked forever), and removing a part can never delete an unrelated
  same-named plan's registry row.
- **Redeploy guards against silent re-parenting.** Installing a part
  whose name is deployed under a different plan is a hard error unless
  the incoming part declares the name in `replaces` or `--force` is
  given (then a loud warning names both plans); `wright provide` refuses
  a name owned by a plan with deployed parts.

## [5.3.19] - 2026-08-12

### Changed
- **`wright upgrade` detects stale plans by content, not just version.** A
  deployed plan is now rebuilt when its manifest changed since deploy —
  the recorded plan checksum no longer matches, or, for pre-provenance
  deployments without a checksum, the declared outputs no longer match the
  registered parts. Previously only an (epoch, version, release) change
  qualified, so adding an output without a version bump never triggered a
  rebuild. Outdated scanning walks plans rather than parts, so
  multi-output plans are evaluated exactly once.
- **Warning visibility in terminal output.** `wright install`'s `Finished`
  line reports the run's warning count (e.g. `install in 3.2s (2
  warnings)`), deploy-time dependency warnings name the part and the
  dependency involved, and the reverse-dependency rebuild notice moved
  from `also upgrading ...` to the standard `Cascading` action line.

## [5.3.18] - 2026-08-12

### Added
- **Plan-level targets for `wright files` and `wright remove`.** Both
  commands resolve the universal plan/output identifier: `plan` or `plan:*`
  addresses every deployed output of a plan, while `output` or
  `plan:output` addresses a single output. A bare name that matches both a
  plan with deployed outputs and an output is rejected as ambiguous, and
  the error names the absolute forms to use. `plan:output` membership is
  now validated — naming the wrong plan is an error instead of silently
  acting on the output.

## [5.3.17] - 2026-08-10

### Changed
- **`wright upgrade` now explains why reverse dependencies are rebuilt.**
  The "also upgrading" notice lists each pulled-in plan with the rebuilt
  dependency that triggered it (e.g. `aegis (link-depends on optics)`),
  sorted deterministically. `--dry-run` annotates pulled-in plans with the
  same reason.

## [5.3.16] - 2026-08-08

### Fixed
- **Upstream-only `=` constraints now match any release of that version.**
  Deploy-time constraint checks compared `foo = 1.2` against the full
  `1.2-1` string, so the Eq never held and every sibling pin emitted a
  spurious warning. Constraints naming a release (`foo = 1.2-3`) are still
  compared against the full `version-release`.

## [5.3.15] - 2026-08-08

### Fixed
- **`${VERSION}` in `[[output]] runtime_deps` is now expanded at seal time.**
  Split outputs pinning a sibling (e.g. `optics:flux = ${VERSION}`) seal with
  the source plan's current version instead of the literal placeholder, which
  never satisfied deploy-time constraint checks and produced spurious
  "requires ... but the available version is ..." warnings.

## [5.3.14] - 2026-08-08

### Added
- **`-n`/`--dry-run` on `wright merge`, `wright remove`, and `wright
  upgrade`.** `merge --dry-run` prints `[dry-run] merge -> <root>` plus the
  resolved archive list with zero side effects. `remove --dry-run` prints the
  ordered removal plan (recursive dependents first, cascade orphans included)
  without starting any transaction. `upgrade --dry-run` resolves the upgrade
  set, including reverse-dependency expansion, and prints it before any build.
- **`--json` on `wright list`, `wright files`, `wright owner`, and `wright
  history`.** `list --json` emits an array of
  `{"name","version","release","epoch","arch","origin","plan_name"}`,
  `files --json` emits `{"part","files":[...]}`, `owner --json` emits an
  array of `{"path","owners":[...]}`, and `history --json` emits an array of
  `{"timestamp","session_id","command","part","action","old_version","new_version","status"}`.
  Empty results print `[]`. `owner` still exits 1 when any path is unowned
  (the JSON is printed first, the error report on stderr).
- **`--json` on `wright check`.** Emits
  `{"scope","mode","issue_count","issues":[...]}` where each issue carries a
  `check` tag (`missing-file`, `broken-dependency`, `unresolved-soname`,
  `database-integrity`, `shadowed-file-conflict`, `check-error`). The exit
  code contract (0 = clean, 1 = issues found) is unchanged and remains the
  primary machine interface.
- **`--root` on `wright provide`, `list`, `files`, `owner`, and `history`** —
  every command that reads or writes a target root's database now accepts it,
  joining `install`, `upgrade`, `remove`, `merge`, `check`, `doctor`, and
  `launch`.
- **`-f` short for `--force` on `wright merge` and `wright remove`.**
  Short-flag allocation is now globally unique: `-f` force, `-n` dry-run,
  `-c` clean, `-d` deps, `-r` rdeps, `-t` tree, `-l` long, `-o` orphans,
  `-p` print-parts.
- **Hidden alias `--match-policies` for `wright resolve --match`**, matching
  `wright install`.

### Changed
- **`wright install --rdeps` now works as documented.** Forward dependencies
  and reverse dependents are independent axes: `--deps` picks the forward
  domain (default `all`), a bare `--rdeps` means `link`, and omitting
  `--rdeps` skips reverse expansion. Previously `--rdeps` was wrongly folded
  into the forward domain.
- **`wright install --dry-run` performs full resolution** and prints the wave
  plan — `[dry-run] install -> <root>`, `would forge and deploy N package(s)
  across M batch(es):`, then one `batch N:` line per batch — instead of
  echoing the raw targets.
- **`wright prune` no longer requires `--latest`.** Latest-retention is the
  only mode; bare `wright prune` dry-runs and `wright prune --apply` deletes.
- **`--db` is now truly global.** Like `--config`, `-v`, and `--quiet`, it
  may appear after the subcommand.
- **`-v` and `--quiet` now conflict** (clap error) instead of silently
  applying a precedence. Verbosity mapping: default `info`, `-v` = debug,
  `-vv` = trace, `--quiet` = warnings and errors only.
- **Unified error and exit conventions.** No operation calls `process::exit`
  mid-command; every failure produces the cargo-style multi-line failure
  report on stderr and exits 1. SIGINT exits 130.
- **Positional value names unified.** Plan-ish positionals render as `TARGET`
  everywhere, part-ish positionals as `PART`, and `provide`'s version
  positional as `VERSION`.
- **`wright remove`'s summary now says "Uninstall deployed parts"**, matching
  the project terminology.
- **Documentation brought in line with the CLI.** `memory_limit` is
  documented in MB; `plans_dir`, `forge_dir`, `folios_dir`, and `store_dir`
  are documented consistently; removed commands (`sysupgrade`, `query`,
  `verify`, `pack`, `apply`) and removed flags were dropped from guides; the
  lifecycle is named with real command names (`resolve → build → package →
  merge`); the README quick start teaches the one-command `wright install`
  flow; broken internal links were fixed. ADR-0030 (single database),
  ADR-0031 (folio manifest amendments), and ADR-0032 (CLI surface
  consistency) record the durable decisions.
- **Internal: oversized modules split into submodule directories** —
  `foundry/charge`, `foundry/forge`, `operations/install`,
  `isolation/native`, and `wright-plan/manifest`. Pure code motion; no
  behavior or public-API change.

### Fixed
- **Reverse-dependency expansion fired only for `--rdeps=all`.** A bitflags
  `contains(ALL)` bug gated the expansion; any non-empty rdeps domain now
  expands, so `upgrade` (link rdeps) and `resolve --rdeps` work as
  documented.
- **`wright merge` help examples** previously showed `wright install`
  examples, including the removed `--invalidate` flag.
- **`wright list | head` no longer panics.** The binary restores the default
  SIGPIPE disposition, so piped output dies quietly instead of aborting with
  exit 101.

### Removed
- **`wright launch` without `--root` (breaking).** `--root` is now required;
  pass `/` explicitly for the live system. It previously defaulted to `/`
  silently.
- **Short flags `remove -r`, `remove -c`, `lint -r`, `list -r`, `clean -p`,
  and `clean -l` (breaking).** The affected options (`--recursive`,
  `--cascade`, `--parts`, `--logs`, …) remain available in long form, keeping
  short-flag allocation globally unique.
- **`--deps=forge` hidden value alias (breaking).** Only `build` is accepted.

## [5.3.13] - 2026-08-04

### Added

- Restored the standalone `resolve`, `package`, `clean`, and `prune` commands.
  `resolve` supports dependency and reverse-dependent filters plus tree output;
  `package` seals existing builds; and cleanup commands default to scoped or
  dry-run behavior.
- `wright lint` now reports static plan-quality diagnostics for unsupported
  paths, hardcoded versions, and placeholder metadata.

## [5.3.12] - 2026-07-31

### Added
- **`wright install --clean` clears forge state before building.** It performs
  a from-scratch forge for plans selected by normal install resolution without
  redeploying plans that are already up to date. `--force` continues to imply
  a clean forge and also forces redeployment.

### Changed
- **Isolated builds now fail closed.** `relaxed` and `strict` builds require
  their Linux namespaces, including a user namespace even when Wright runs as
  root. If the environment denies namespace creation, Wright stops before the
  stage command starts instead of silently running it on the host. Select
  `isolation = "none"` explicitly to allow host execution. Isolated executors
  must now use absolute command paths, and the runner sets `no_new_privs`
  before execution.
- **Namespace setup now runs in a single-threaded helper process.** The main
  Tokio application re-enters the same `wright` binary before creating the
  helper's runtime, so fork, namespace, mount, and root-pivot work no longer
  runs in a child of the multithreaded application. Output streaming,
  cancellation, timeout enforcement, and stage exit status remain preserved,
  and helper/protocol failures fail closed.

### Fixed
- **Explicit upgrades now detect version changes for multi-output plans.**
  `wright upgrade <plan>` now compares the plan record directly instead of
  assuming that an installed output has the same name as its plan.
- **Isolation defaults now follow their documented precedence.** Omitting a
  stage's `isolation` inherits the executor default and then
  `build.default_isolation`; the manifest parser no longer replaces omission
  with `strict` before the engine can resolve it. The effective policy is also
  recorded in part provenance. Stage hooks, environment, executor settings,
  and isolation policy now participate in checkpoint hashes, so a policy
  change cannot reuse a layer built under different conditions.
- **Custom executor `required_paths` are now mounted.** Each declared path is
  validated and bind-mounted read-only at the same absolute path inside an
  isolated stage. Missing or relative required paths now fail before the
  executor starts instead of being silently ignored.
- **Audited dependency vulnerabilities in the compiled graph were patched.**
  Git and TLS validation dependencies were upgraded, SQLx is now limited to
  the SQLite and Tokio/Rustls features Wright uses, and the unmaintained
  `number_prefix` dependency was removed.

## [5.3.11] - 2026-06-23

### Added
- **`wright build --seal` seals forged staging trees into part archives.**
  After the forge completes, each base's staging tree is sealed into a
  `.wright.tar.zst` in `parts_dir` without deploying. Restores the
  build → seal → merge workflow for preparing archives ahead of
  `wright merge`. Bootstrap tasks are skipped: their staging trees are
  MVP intermediates, and the post-bootstrap full forge of the same base
  seals the real output.

### Changed
- **Runtime dependency cycles no longer abort deploy.** Runtime
  dependencies may legitimately form cycles between deployed parts
  (`systemd` ↔ `dbus` is the canonical case). `sort_dependencies`
  previously hard-failed on any cycle; the back-edge is now logged at
  `WARN` with a `deploy.dependency_cycle` tracing event and skipped, so
  deploy proceeds with a best-effort ordering instead of aborting.

### Fixed
- **Deploy hooks now work with a relative `--root`.** The hook runner
  changes the child's working directory to `/` before invoking
  `chroot <root>`, so a relative root such as `build/rootfs` resolved
  against `/` and chroot exited with status 125. The root path is
  canonicalized before any directory change.
- **Sealing refuses an empty staging tree.** A stale checkpoint or cleaned
  workshop could let `wright build --seal` pack a part containing only
  `.PARTINFO`/`.FILELIST` and zero payload files; merging such a part
  silently deploys nothing. `create_part` now fails with a clear error
  asking for a `--force --clean` reforge.
- **Diagnostic lines are no longer hidden in non-terminal environments.**
  `MultiProgress::println` silently discards lines when the draw target
  is hidden (piped stderr, CI, cron), so errors and action lines routed
  through it vanished in exactly the environments where they matter
  most. A new `term_println` helper detects a hidden draw target and
  falls back to plain stderr, keeping diagnostic output visible.

## [5.3.10] - 2026-06-10

### Added
- **Parts now record build provenance (ADR-0023).** `.PARTINFO` gains a
  `[provenance]` section sealed into every new part: the SHA-256 of the
  plan source that produced it, per-source checksums/locators with
  variables expanded, the sealing `wright` version, and the weakest
  isolation level the build declared. Install and upgrade mirror these
  facts onto the registered plan row, and `wright doctor` now reports
  plans whose source changed since their parts were installed. Drift is
  advisory — it suggests a rebuild, never fails doctor. Parts sealed by
  earlier versions simply lack the section and are skipped.
- **Local sources support `as` to override the cached and work-directory
  filename**, matching the existing field on http sources.

### Changed
- **Non-archive http and local sources land in `${WORKDIR}` under their own
  basename.** The part-name prefix on cached source files exists to
  namespace the shared source cache; it previously leaked into the work
  directory, forcing plans to reference names like
  `${WORKDIR}/sing-box-sing-box.service`. Two sources that resolve to the
  same work-directory file are now rejected instead of silently
  overwriting one another.

## [5.3.9] - 2026-06-05

### Fixed
- **Shallow git source extraction now checks out refs from Wright's private
  cache namespace.** Shallow fetches store requested refs under `refs/wright/*`
  to avoid broad branch and tag negotiation, but extraction still cloned the
  cache as if the upstream tag or `origin/<ref>` existed locally. Git sources
  such as `ref = "v${VERSION}"` now fetch the private cached ref into the build
  checkout before resolving it, so tagged shallow sources extract reliably.

## [5.3.8] - 2026-06-04

### Fixed
- **Shallow git sources no longer falsely report "upstream history rewritten" on
  every update.** Shallow fetches mirrored every upstream branch and tag
  (`+refs/heads/*` / `+refs/tags/*`) with a depth. Active upstreams routinely
  rebase or force-push side branches, so libgit2 aborted the shallow negotiation
  with an ODB error even when the ref being built was untouched — which Wright
  misdiagnosed as a force-push and recovered from with a full re-clone on every
  build. Shallow fetches now request only the single ref they need (stored in a
  private `refs/wright/*` namespace), and the recovery path no longer accuses the
  upstream of rewriting history. Full (non-shallow) clones still mirror, so
  arbitrary commit hashes keep resolving.
- **Incremental builds no longer recompile and relink the whole crate every
  time.** `build.rs` declared `cargo:rerun-if-changed=src/cli/wright.rs`, a file
  that does not exist (the binary lives at `src/bin/wright.rs`). Cargo treats a
  `rerun-if-changed` path that points at a missing file as permanently stale, so
  the build script reran on every invocation, re-emitted its `rustc-cfg`, and
  forced a full rebuild and link of the `wright` crate even with no source
  changes. The script now watches the `src/cli` directory it actually compiles,
  so unchanged builds finish from cache in well under a second.

## [5.3.7] - 2026-05-30

### Changed
- **Clearer git fetch failure when upstream history is rewritten.** A force-push
  upstream leaves the cached clone referencing commits the remote no longer has,
  which previously surfaced as an opaque `object not found ... class=Odb` error.
  The message now explains the likely cause and prints the exact cache directory
  to remove before retrying.

### Fixed
- **Source `extract_to` now expands `${VERSION}` and other variables.** The
  `extract_to` field on `git`, `http`, and `local` sources was used verbatim,
  even though the sibling `url`/`ref`/`path` fields already supported
  `${VAR_NAME}` substitution. It now goes through the same expansion, so paths
  like `extract_to = "vendor/lib-${VERSION}"` work as expected.
- **Builds no longer fail mid-stage with `EBUSY: Device or resource busy`** when
  mounting a stage overlay (e.g. `04-check`). Each stage's overlay was torn down
  with a *lazy* unmount (`MNT_DETACH`), which detaches the mount but leaves the
  overlay superblock alive until its references drop — keeping the just-finished
  stage's `layers/NN-stage` directory pinned as an in-use `upperdir`. The next
  stage lists that same directory as a `lowerdir`, and overlayfs refuses to
  reuse an in-use upperdir, failing with `EBUSY`. Stage overlays are now
  unmounted synchronously (retrying briefly on `EBUSY`, with a lazy detach only
  as a last resort), and stage mounts retry on `EBUSY` as a safety net.

## [5.3.6] - 2026-05-24

### Added
- **`wright owner <FILE>...`** — reverse lookup that names the deployed part
  owning a given file, the inverse of `wright files`. Relative paths resolve
  against the current directory and existing paths are canonicalised so the
  lookup matches the path recorded in the database; missing paths are looked
  up as-is so you can still query files that were deleted out-of-band. With
  multiple arguments each line is prefixed with the resolved path, and any
  file claimed by more than one part (a conflict surfaced by `wright check`)
  prints all owners. Exits non-zero if any path is unowned.

## [5.3.5] - 2026-05-22

### Changed
- **Quieter `wright upgrade` output** — the redundant `upgrade set: <targets>`
  line, which just echoed the names the user had already typed, is gone. When
  the resolver pulls in link reverse-dependencies the user did not name, those
  extras are now announced as `also upgrading (rdeps): foo, bar` instead.

## [5.3.4] - 2026-05-22

### Fixed
- **Clearer download failures, and no retrying of permanent errors** — a failed
  download warning previously wrapped an error string that already contained the
  URL, so the URL and the word "failed" each appeared twice on one line. Worse,
  every failure was retried up to 3 times — including HTTP 404, which cannot
  succeed on retry — producing repeated "Retrying…" noise before failing anyway.
  Download errors are now classified as transient (connection drops, timeouts,
  5xx, 408, 429) versus fatal (4xx, HTML redirect pages, local-disk errors);
  only transient ones retry. Messages name the URL exactly once.

## [5.3.3] - 2026-05-22

### Fixed
- **Ctrl-C now cancels the non-build phases too, and a second Ctrl-C
  force-quits** — the reaper added in 5.3.2 only killed the compile running
  inside the sandbox, so a Ctrl-C during source fetch/extract, packaging
  (compression), or deploy still ran to the end of that phase before stopping.
  The cooperative cancel flag is now checked at every sequential boundary
  (between batches, before sealing each package, before deploy, before a fresh
  fetch), so the first Ctrl-C bails promptly in those phases. A **second
  Ctrl-C / SIGTERM force-quits immediately** (exit 130); the interrupted
  delivery transaction is journalled and cleaned up by crash recovery on the
  next run. The signal handler shared by `build` and `install` was de-duplicated
  into `isolation::reaper::spawn_signal_handler`.

## [5.3.2] - 2026-05-22

### Fixed
- **Ctrl-C now stops the whole `wright launch` / `build` / `install` run
  promptly** — previously the cooperative cancel flag was only polled at batch
  boundaries while the in-flight compile processes ran in their own process
  group (direct-exec path) or PID namespace (sandboxed path), so the terminal's
  SIGINT never reached them and the run appeared to hang until the current batch
  finished. Build subprocesses now register in a reaper that the SIGINT/SIGTERM
  handler uses to SIGKILL the entire build tree on cancel, unblocking the
  waiting threads so the transaction rolls back and the process exits at once.

## [5.3.1] - 2026-05-20

### Fixed
- **Plan-level deploy hooks during launch** — Plan-level `pre_install`, `post_install`, etc. hooks are now correctly disabled during the `wright launch` bootstrap phase, as they are meant to run natively on the fully provisioned target system. Post-launch provisioning should be done via folio `[[hook]]` entries instead.

## [5.3.0] - 2026-05-16

### Added
- **`wright launch` unified pipeline** — folio mode and plans mode now flow
  through a single `LaunchSource` enum and a single resolve → sync → install →
  hooks pipeline. Dry-run has zero side effects (no skeleton, no DB writes, no
  source sync).
- **All artefact paths redirected into the target root** — `parts_dir`,
  `store_dir`, `source_dir`, `logs_dir`, and `forge_dir` are all rewritten to
  target-local paths during launch. The generated `/etc/wright/wright.toml`
  inside the target matches the paths launch actually used.
- **`--folios <DIR>` flag** — peer override to `--plans <DIR>` for one-off
  folio discovery. Folios are now strict peers of plans.
- **Folio hooks (`[[hook]]`)** — folio manifests support `[[hook]]` tables with
  `stage` and `script` fields. Hooks run on the host after all plans are
  deployed, with `$WRIGHT_ROOT` and `$ROOT` set to the target root. Only
  `stage = "post-launch"` is recognised; other values are parse errors.
- **Proactive stale overlay mount cleanup** — `Foundry::build()` scans the
  build root on startup and lazy-unmounts any orphaned overlay mounts left by a
  prior crash or SIGKILL. Prevents the recurring `Device or resource busy`
  error when re-running `wright launch` after an interrupted build.
- **SIGTERM handling** — `wright build` and `wright install` (used by
  `wright launch`) now catch `SIGTERM` in addition to `Ctrl-C`, roll back the
  current delivery transaction, and abort at the next batch boundary.

### Changed
- **Folio schema is strict** — `FolioManifest`, `FolioMeta`, `FolioProvide`,
  and `Hook` all use `#[serde(deny_unknown_fields)]`. Unknown keys fail at
  parse time with a precise message.
- **`Hook.stage` is now a typed enum** (`HookStage::PostLaunch`). Unknown
  stages are parse errors; the previous warn-and-skip behaviour is gone.
- **Folio discovery is peer-based** — `folio::expand` and `find` consult
  only `--folios <DIR>` (if given) and `general.folios_dir`. The
  `<plans_dir>/folios/` fallback is removed in both `launch` and `install`.
- **`LaunchRequest` shape** — three parallel optionals (`folio`, `plans`,
  `plan_targets`) replaced by `source: LaunchSource`.
- **Folio API** — `folio::expand_folio_references` → `folio::expand`
  returning an `Expansion` struct. `folio::read_manifest` /
  `folio::parse_manifest` → `FolioManifest::load` / `FolioManifest::parse`.
- **`wright.toml.example` rebuilt** to match the real `GlobalConfig`
  schema. Removed stale `groups_dir`; renamed `build_dir` to `forge_dir`;
  added `folios_dir`, `store_dir`, `extra_plans_dirs`, network knobs.

### Removed
- **`[config]` table** — the entire `[config]` table (`hostname`,
  `timezone`, `locale`, `services`) has been removed from folio manifests.
  These settings were forcing Wright to act as a configuration-management
  system, which is outside its core mission as a plan combinator. Folios
  that used `[config]` must migrate everything to `[[hook]]` declarations:
  ```toml
  [[hook]]
  stage = "post-launch"
  script = """
  echo "myhost" > $ROOT/etc/hostname
  ln -sf ../usr/share/zoneinfo/UTC $ROOT/etc/localtime
  echo "LANG=en_US.UTF-8" > $ROOT/etc/locale.conf
  ln -s /etc/sv/sshd $ROOT/var/service/sshd
  """
  ```
- **`FolioMeta.arch`** — informational-only field with no behavioural
  effect; removed.
- **`<plans_dir>/folios/` discovery fallback** — folio source no longer
  lives inside the plans tree. Move folios to `folios_dir` or pass
  `--folios <DIR>`.
- **`folio::FOLIO_MANIFEST_NAME` constant** — unused.

## [5.2.4] - 2026-05-16

### Added
- **systemd service enablement in `wright launch`** — `apply_folio_config` now detects the target init system by checking for `/etc/sv`. If absent, it falls back to systemd-style enablement: `getty@*` units are linked into `getty.target.wants`, and all other services are linked into `multi-user.target.wants`. This allows `[config].services` in folio manifests to work on systemd-based systems.

## [5.2.3] - 2026-05-16

### Fixed
- **OverlayFS lowerdir stacking order** — `source_dir` was pushed first into the `lowerdir` list, which in overlayfs syntax (leftmost = topmost) made it the highest lower layer. Stage-layer whiteouts (e.g. `rm -rf ell` in a prepare script) were therefore masked by the pristine source tree. `source_dir` is now appended last so it sits at the deepest position, matching the documented intent and the hard-link fallback path in `populate_target`.

## [5.2.2] - 2026-05-16

### Fixed
- **Removed implicit recursive scan of current working directory** — `plan_search_dirs` previously appended `std::env::current_dir()` to the plan search path, causing `wright install` to recursively traverse the entire CWD (e.g. `$HOME`) and emit spurious warnings for unrelated `plan.toml` files (such as those inside `gemini-cli` bundles). Plans are now discovered only in `plans_dir` and `extra_plans_dirs` as configured. Local plans can still be referenced by explicit path (`./myplan`) or by adding `.` to `extra_plans_dirs`.

## [5.2.1] - 2026-05-15

### Fixed
- **Spurious "Runtime dependency not deployed" warnings during multi-batch installs** — `warn_about_runtime_dependencies` only checked the current batch and already-installed parts, so dependencies scheduled in later batches triggered false-positive warnings. The deploy path now receives the full set of upcoming outputs across all batches and skips the warning when the dependency is known to be deployed later.

## [5.2.0] - 2026-05-15

### Added
- **Cargo-style CLI output** — every user-facing message now renders as a 12-character right-aligned bold-green verb followed by a target string, matching the visual cadence of `cargo`. See [ADR-0021](docs/adr/0021-cargo-style-span-driven-output.md) and [docs/dev/tracing-output-design.md](docs/dev/tracing-output-design.md).
- **Span-driven persistent live rows** — long-running work (per-stage forge, source download, seal, deploy) appears as a live spinner row at the bottom of the terminal for the duration of its tracing span. Rows appear and disappear automatically; no per-call-site `ProgressBar` plumbing.
- **`Sealing` and `Deploying` action lines** — the full install lifecycle is now visible. `Sealing <plan>` shows during archive packaging; `Deploying N parts` (or `Deploying batch K/M (N parts)` for multi-batch installs) shows during the delivery transaction.
- **Per-source parallel fetch** — `Forger::fetch` now runs all source futures concurrently via `futures_util::future::try_join_all`, bounded by a new `Forger.network_pool` semaphore.
- **`network.max_concurrent_downloads` config** — default `8`. Caps concurrent source downloads across the whole process; tune up for fast pipes and many small plans, tune down for fragile mirrors.
- **CPU-sized compile pool** — `compile_lock` migrated from a binary mutex to `tokio::sync::Semaphore` sized at `total_cpus`. Each `compile` stage acquires `compile_cpu_count` permits, so single-core compiles no longer block the whole batch on a multi-core box.
- **Cargo / anyhow-style failure reports** — terminal failures now emit a multi-line block: `error: <headline>` / `Caused by:` block / `See <log path>`. The cause chain is reconstructed by splitting the flattened `WrightError` Display and dropping variant prefixes.
- **`Failed` and `Aborted` terminal verbs** — Cargo-style red 12-col verb lines for workflow-terminal failures and Ctrl+C interrupts. New macros `cli_failed!` and `cli_aborted!`.
- **Batch processing documentation** — added `docs/explanation/batch-processing.md` explaining how tasks are grouped into waves, why batches are sealed and deployed as a unit, and how per-task independence works inside a batch.
- **Dependency DAG documentation** — added `docs/explanation/dependency-dag.md` explaining Wright's two separate DAGs (build dependency DAG for batch construction and runtime dependency DAG for deploy ordering).

### Changed
- **`Forger::clean` is overlay-mount-aware** — replaces the previous one-shot `remove_dir_all` with `force_clean_dir`, which scans `/proc/self/mounts` for stale overlay mounts under the build root, lazy-unmounts each (deepest first), and retries the removal. Fixes the recurring `Device or resource busy (os error 16)` failures on re-forge after a prior crashed run.
- **Reworded technical warnings** — `OverlayFS mount returned ESTALE/EBUSY; repairing stale mount state and retrying` was demoted from `warn!` to `debug!` since the recovery is automatic. `Failed to write forge key` demoted to `debug!` as an internal cache-marker miss. `OverlayFS mount requires CAP_SYS_ADMIN` reworded to `overlay mount needs root (or CAP_SYS_ADMIN); using slower directory-based layering instead`.
- **Rewrote every status command's output** — `wright doctor`, `wright check`, `wright lint`, `wright remove`, `wright provide` no longer emit ad-hoc `println!` clusters with `.green()` / `.red()` / `"OK"` / `"FAILED"`. Each command now uses verb action lines (`Checking …`, `Linting …`, `Removing …`, `Providing …`) and a single terminal `Finished` line per command.
- **Implicit-silence on intermediate completion** — there is no longer a `Compiled foo` / `Fetched foo` / `Extracted foo` past-tense scroll after each step. The next `-ing` action implies the previous step succeeded. Per-stage completion still goes to the structured file log.
- **`util::logging::today_log_path`** — the failure-line hint now points at the actual rolling-daily file (`wright.log.YYYY-MM-DD`) instead of the non-existent `wright.log`.
- **Log verb consistency** — batch-level progress lines now use `Forging` instead of `Building`, aligning CLI output with the project's core `forge` terminology.

### Removed
- **Old spinner API** — `new_plan_pipeline_spinner`, `new_source_spinner`, `new_source_transfer_bar`, `new_build_flow_spinner`, `set_source_bytes`, `set_source_git_objects`, and `ProgressBarGuard` are gone. Replaced by `cli_span!` + `record_bytes`. The two-tier `[*]` / `[plan-name]` spinner system no longer exists.
- **`progress: Option<ProgressBar>` plumbing** — removed from `PipelineContext`, `Pipeline`, `DriveOptions`. Long-running operations open a span instead.
- **`cli_info!` macro** — renamed to `cli_action!(verb, ...)`; the verb is now a required argument so authors choose deliberately at each callsite.

### Fixed
- **Documentation path errors** in `docs/explanation/plan-pipeline.md` — corrected `src/planning/execute.rs` to `src/seal/execute.rs` and `src/transaction/install.rs` to `src/transaction/deploy.rs`.
- **Broken index link** — removed non-existent `apply-design.md` link from `docs/explanation/index.md`.

## [5.1.5] - 2026-05-14

### Fixed
- **Misleading "already completed" log with `--force`** — built-in stages (fetch, verify, extract) handled externally by the Builder were logged as "skipped (already completed)" when `--force` disabled the checkpoint system. The message is now suppressed in that path; it only appears during genuine checkpoint resume.
- **Stale overlayfs mount causing EBUSY on re-forge** — `ensure_clean_dir` now detects EBUSY (os error 16) from a lingering overlay mount at `<build_root>/target`, lazy-unmounts it, and retries the directory removal instead of emitting a cryptic warning.
- **Batch summary log indentation** — removed a spurious extra space in the "batch N/M" progress line.

## [5.1.4] - 2026-05-14

### Fixed
- **OverlayFS layer ordering** — `mount_overlay()` built the `lowerdir=` list in forward pipeline order, causing earlier (unpatched) stages to shadow later (patched) stages in the overlay merge. Reversed the iteration so later pipeline stages sit higher in the stack and correctly take precedence, matching the hard-link fallback semantics.
- **Missing failure record in checkpoint** — stage failures were not persisted to `.wright-pipeline.json` (the `mark_failed` method existed but was never called). Failures are now recorded with their input hash, so resume logic can distinguish a failed stage from a fresh "pending" one on retry.

## [5.1.3] - 2026-05-14

### Added
- **Build plan summary log** — `execute_install` now logs the full build plan (batch count, per-batch entries with pipeline labels) before forging begins, giving operators a preview of what will be built.
- **Launch integration tests** — 10 integration tests for `wright launch` covering folio mode, plans mode, dry-run, convergence, assumptions registration, post-install configuration, target skeleton structure, `/` refusal, nothing-to-do errors, and multi-plan launches (`tests/integration/launch_test.rs`).

### Fixed
- **`assume_part` database schema mismatch** — the INSERT for externally-provided plans referenced `description` and `license` columns that were dropped by migration 014, and the `ON CONFLICT` clause used the obsolete `(plan_id, name)` constraint (changed to `UNIQUE(name)` in migration 008). Both caused `wright assume` and folio-driven `wright launch` to fail when registering external parts.

### Changed
- **Rust 2024 idiom modernization** — replaced nested `if let` with chain syntax (`&&`), removed redundant `.map_err(Into::into)` patterns, simplified closures to function references, and replaced `return Err(...)` with bare `Err(...)` where appropriate across the codebase.
- **Terminology** — "delivery pipeline" → "delivery workflow" in documentation.

## [5.1.2] - 2026-05-13

### Fixed
- **Stale overlayfs mounts blocking forge** — `LayerManager` now implements `Drop` to auto-unmount on panic or early return. `reset_target_dir()` retries `umount2(MNT_DETACH)` with exponential backoff on transient `EBUSY`. `mount_overlay()` handles `EBUSY` alongside the existing `ESTALE` recovery, unmounting and retrying the mount.

## [5.1.1] - 2026-05-13

### Added
- **`wright check --files`** — verify every deployed file recorded in the database exists on disk and is the correct type (file/symlink/directory). Detects files deleted by external tools or partially-uninstalled parts.
- **File existence check in `wright doctor`** — the comprehensive health check now includes deployed file verification alongside its existing integrity, dependency, and ELF checks.

### Fixed
- **Spurious rollback journal warnings** — `commit()` and `replay_journal()` no longer emit `WARN: Failed to remove rollback journal: No such file or directory` when the journal was never written (e.g. purely cached installations). The `ENOENT` case is now quietly ignored.

### Changed
- **`build --rebuild` renamed to `build --force`** — the `-R`/`--rebuild` flag is now `-f`/`--force`, consistent with `install --force`, `launch --force`, and other subcommands. The short flag changed from `-R` to `-f`.
- **`doctor` delegates to shared health engine** — `execute_doctor` now calls `health::run_standard_checks` instead of duplicating the integrity + files + deps + ELF orchestration from `check`.
- **Tightened `pub(super)` visibility** — `RawManifest`, `RawPlanMetadata` (plan manifest parsing) and `parse_hooks_from_db` (transaction hooks) reduced to private; `check` module internal helpers (`integrity_check`, `registry_check`, `elf_check`, `files_check`, and their report structs) reduced to private. None were consumed outside their declaring modules.

## [5.0.2] - 2026-05-12

### Added
- **Plan lifecycle boundaries in logs** — every forge now opens with `[plan] forge started` and closes with `[plan] forge done` (or `[plan] forge failed` on error), giving each plan a clear lifecycle boundary even when multiple plans run concurrently.
- **Resident plan lifecycle spinner** — a persistent spinner at the bottom of the terminal tracks each plan through its full lifecycle (fetch → verify → extract → prepare → configure → compile → check → staging), updating its message to reflect the current stage.
- **`ProgressBarGuard` RAII wrapper** — ensures plan lifecycle spinners are always cleaned up regardless of which return path is taken during forge execution.

### Changed
- **Documentation restructured** — `install-transaction-design.md` renamed to `delivery-recovery.md`, `system-building-guide.md` replaced by `filesystem-hierarchy-standard.md`, and `bootstrap-new-system.md` rewritten to reflect the folio-based launch workflow.
- **Documentation style guide moved** from `docs/reference/` to `docs/dev/` per Diátaxis conventions.
- **Terminology updated** — `pack`, `launch`, and `overlay` definitions in the reference now reflect the folio era.

## [5.0.1] - 2026-05-12

### Changed
- **`--root` moved from global to local options** — `--root` is now a per-command option on `merge`, `install`, `upgrade`, `remove`, `check`, `doctor`, and `launch`, rather than a global option inherited by every subcommand. Fixes `--root` appearing in help for commands where it has no effect (e.g. `list`, `build`, `lint`).
- **`--db` made non-global** — `--db` remains a top-level option but no longer propagates as a global argument. Use `wright --db <path> <subcommand>` instead of `wright <subcommand> --db <path>`.

## [5.0.0] - 2026-05-12

### Added
- **Two-layer delivery recovery** — `wright install` now uses a Content-Addressed Storage (CAS) layer to skip redundant forge+seal work across runs, and a Write-Ahead Log (WAL) in SQLite (`delivery_transactions` + `transaction_ops` tables) to survive crashes during the deploy phase. Any `wright` command automatically recovers interrupted deliveries at startup.

### Breaking Changes
- **Workflow system removed** — the SQLite-backed workflow DAG scheduler (`src/workflow/`) has been deleted. Commands now execute build/package/install waves directly using the existing file-system checkpoint mechanism for resume support. This eliminates the `workflow_steps`, `workflow_runs`, and `step_dependencies` database tables.
- **`--invalidate` flag removed** — `wright package` and `wright install` no longer accept `--invalidate`. Resume state is managed purely through builder staging checkpoints; use `--clean` or remove `build_dir` contents to force full rebuilds.

### Changed
- **Direct batch execution** — `wright apply`, `wright build`, `wright package`, and `wright install` now schedule plan execution directly via `FuturesUnordered` with concurrency limits derived from available CPUs, removing the intermediate workflow builder abstraction.
- **Builder checkpoint resume preserved** — stopping a build mid-stage and re-running the same command resumes from the last completed stage via `StagingCheckpoint`, without requiring workflow step tracking.

## [4.2.1] - 2026-05-11

### Added
- **`wright doctor` command** — comprehensive system health check that runs all checks from `wright check --deep` plus a global parts_dir dependency closure scan. Detects missing providers and stale dependencies across the entire archive collection. Use after batch installations.

### Changed
- **Package-time ELF lint warnings removed** — advisory warnings for stale declarations and unmapped SONAMEs are no longer emitted during `wright package`. In batch builds the dependency closure is typically incomplete, making these warnings unactionable noise. They now surface globally via `wright doctor` after installation.

### Fixed
- **Unreachable broken plans no longer block builds** — `build_dep_map` now parses only the plans actually in the build set and their direct dependencies, instead of eagerly loading every plan in the index. A malformed `plan.toml` in an unrelated plan (e.g. `btop`) no longer aborts `wright build`, `apply`, `package`, or `launch`.
- **Bulk validation of reachable plans** — `build_dep_map` collects all parse errors across the build set before returning, so a single `wright build` invocation reports every malformed plan rather than failing on the first one.
- **`PlanIndex::load_all` resilience** — individual parse errors during bulk manifest loading are now logged as warnings and skipped, instead of aborting the entire operation. This protects commands like `wright resolve` from unrelated broken plans.

## [4.2.0] - 2026-05-10

### Breaking Changes
- **Pack format removed** — the `.wright.pack.tar` artifact format and `wright pack` command have been removed. The pack format solved distribution but did not provide a true source-first bootstrap path or host isolation.
- **`wright launch` no longer accepts pack files** — launch now accepts either `--group <file>` for a `group.toml` manifest or `--plans <dir>` with explicit plan names or `@group` references.
- **`pack_dirs` configuration removed** — the `general.pack_dirs` setting is no longer recognized.

### Added
- **Group manifest (`group.toml`)** — a pure declaration that names plans, assumed externals, and optional post-install system configuration (`[config]` with hostname, timezone, locale, and runit services). See `docs/reference/group-manifest.md` and ADR-0015.
- **`wright launch --group <file>`** — bootstrap a target root from a group manifest.
- **`wright launch --plans <dir> @<group>`** — reference a group by name when launching from a plans directory.
- **Target root self-containment** — `launch` copies source plans and group manifests into the target root and writes a target-local `/etc/wright/wright.toml`, making the resulting root independently maintainable.

### Changed
- **Host-isolated builds under `--root`** — when `--root` is set (and is not `/`), `build_dir` and `parts_dir` are automatically redirected under the target root, preventing host filesystem pollution.
- **Workflow runner failure reporting** — failed steps now report the associated plan name and step label for easier debugging.
- **PARTINFO error messages** — parsing errors now include the source archive path.
- **Apply workflow force propagation** — the `force` flag is now correctly passed through to package steps in the apply workflow.

### Removed
- All pack-related code: `src/part/pack.rs`, `src/workflow/steps/extract_pack.rs`, `src/workflow/steps/apply_overlay.rs`, `src/workflow/builders/launch.rs`, and `tests/integration/pack_test.rs`.
- ADR-0014 superseded by ADR-0015.

## [4.1.2] - 2026-05-07

### Changed
- **Transaction layer unified under `TransactionContext`** — introduced a single `TransactionContext` type that coordinates filesystem rollback state (`RollbackState`) and audit logging (`transactions` table) for every install, upgrade, and remove operation. Previously each operation manually created a `RollbackState`, recorded a pending transaction, and scattered `update_transaction_status` calls across the success and error paths. This is now centralized: `TransactionContext::begin()` starts the operation, `tx.commit()` finalizes it, and `tx.rollback()` undoes filesystem changes and records the failure.
- **`remove` now supports filesystem rollback** — `remove_part` previously deleted files irreversibly with no recovery path if the database update or a later step failed. It now backs up deletable files to a temporary directory (via rename or copy) before deletion, registers them with `RollbackState`, and restores them on rollback. This brings `remove` to parity with `install` and `upgrade`.
- **Drop-safe transaction guard** — if a `TransactionContext` is dropped without explicit `commit()` or `rollback()`, the filesystem is automatically rolled back via the `Drop` impl, preventing half-finished operations from leaving the target root in an inconsistent state.

### Fixed
- **Database-audit mismatch on partial failure** — in the old install/upgrade paths, a filesystem failure would call `rollback_state.rollback()` and then separately `update_transaction_status(..., RolledBack)`. If the process crashed between those two calls, the database would show `Pending` while the filesystem had already been restored. `TransactionContext::rollback()` performs both atomically from the caller's perspective.

## [4.1.1] - 2026-05-07

### Added
- **Package output directory override** — `wright package --out-dir <PATH>` writes produced archives to a command-specific directory instead of `general.parts_dir`, and the path is part of the package workflow identity so reruns with different output directories do not reuse stale package steps.

## [4.1.0] - 2026-05-07

### Breaking Changes
- **`wright build` no longer packages** — removed `wright build --package` and `wright build --print-parts`. Use `wright build` for staging/output generation, then `wright package [--print-parts]` to create archives.
- **`wright install` is plan-first** — bare install targets are now plan names or plan directories. Wright derives each plan's expected output archive names from the manifest and installs those archives from `parts_dir`. Explicit archive-path installs now use `wright install --path`.
- **Legacy `--resume [HASH]` removed** — the V3 execution-session resume mechanism has been fully replaced by content-addressed workflows. Re-running the same command automatically resumes. Use `--fresh` to discard prior state and start over.

### Added
- **`wright launch` and the pack format** — bare-target bootstrap is now first-class. A `.wright.pack.tar` artifact bundles a `pack.toml` manifest, the part archives it references, and an optional `overlay/` configuration tree. `wright launch --root /mnt/new <pack>` initializes the target's `wright.db`, registers `[[assume]]` entries, installs every `[[part]]` in dependency order with the recorded origin, applies the overlay without clobbering files owned by installed parts, and applies declarative `[config]` (hostname, timezone, locale, runit services). Re-running launch is a convergence operation. `wright launch --plans <DIR>` reuses the `apply` wave engine to fill the target from source. New `wright pack <DIR>` builds packs and `wright pack <FILE> --inspect` reads them. See [ADR-0014](docs/adr/0014-launch-and-pack-format.md).
- **Auto-redirect of `--db` under `--root`** — when `--root` is set without `--db`, the database path now defaults to `<root>/var/lib/wright/wright.db` instead of the host's database, eliminating a footgun where target installs were silently recorded against the host.
- **Workflow-driven resume** — the `build`, `package`, `install`, `launch`, and `apply` commands now share a content-addressed workflow model backed by the `workflows`, `workflow_steps`, `workflow_runs`, and `workflow_step_events` tables. Workflow IDs are `SHA-256(kind, canonical_json(inputs))`, so the same command always maps to the same workflow. Re-running a command automatically skips succeeded steps and retries failed/pending ones — no `--resume` flag needed.
- **Retry limit** — failed steps are retried up to 3 times across all runs. Steps that hit the limit are considered permanently failed and reported as errors.
- **SIGINT handling** — `Ctrl+C` during a workflow run now propagates cancellation through all in-flight steps and records the run as aborted.
- **`wright runs` subcommand** — `wright runs list`, `wright runs show <run-id>`, and `wright runs gc --days 30` for inspecting and pruning run history.

### Changed
- **Operator log cleanup** — source fetch completion logs now show the source label instead of Wright's internal cache filename, avoiding duplicated names such as `xray-xray-tproxy.service`. Install hook stdout/stderr is now routed through structured CLI logs and common `:: ` hook prefixes are normalized.
- **Configure-stage serialization** — parallel build tasks now run `configure` stages one at a time, matching compile-stage handoff behavior and reducing remaining ETXTBSY exposure in shebang-heavy configure scripts.
- **Stage-level incremental builds** — lifecycle stages that completed successfully now write a `.wright-stage-<name>` sentinel in `work/`. On the next build with a matching build key, completed stages are skipped (including their pre/post hooks). This makes repeated `wright build <plan>` nearly instant when nothing changed. `--force` disables sentinel checking and re-runs all lifecycle stages. The `staging` sentinel is invalidated when `staging/` is recreated.

### Removed
- **Dropped `build_sessions` table** — the legacy V1 build progress table (migration 011). It was recreated in migration 005 but never read or written by any Rust code. The `execution_sessions` and `execution_session_items` tables were already dropped in migration 010.
- **Fixed error messages** — "session hash" references in error text corrected to "plan fingerprint".

## [4.0.10] - 2026-05-05

### Fixed
- **OverlayFS `/usr` hierarchy on merged-/usr systems** — after the overlayfs mount, bind-mount host `/usr` into the newroot when the lowerdir has been collapsed to a single directory. This restores the FHS directory hierarchy so that `ld.so.cache` absolute paths (e.g. `/usr/lib/libreadline.so.8`) resolve correctly inside strict isolation. Previously, merged-/usr systems had no `/usr` directory inside the isolation, causing "cannot open shared object file" failures for shells and tools linked against libraries under `/usr/lib`.

### Added
- **ADR-0013** — documents the multi-lowerdir overlayfs isolation design, superseding ADR-0012. Eliminates the pre-copied sysroot in favour of using host system directories as overlayfs lower layers with a per-task writable upper layer.

## [4.0.9] - 2026-05-05

### Changed
- **OverlayFS isolation with per-task upper layers** — strict isolation now mounts the pre-copied sysroot as an overlayfs lower layer with per-task writable upper/work directories.  The previous bind-mount approach (ADR-0010) still exhibited ETXTBSY races on shared inodes; overlayfs with a per-task upper layer eliminates the race because any write-contended file is copy-up'd to a task-private inode.
- **Stage-level ETXTBUSY retry hardened** — bumped from 5 to 10 attempts, capped exponential backoff at ~1s base (was unbounded growth to 3.2s), added randomized jitter to each retry delay, and tagged retry log lines with the package name.  The deterministic backoff caused N parallel retriers to wake at the same instant and re-collide on the same shared inode; jitter de-synchronizes them so they spread across the recovery window.

### Fixed
- **ETXTBSY race in parallel builds** — multiple concurrent `execve()` calls on the same shared inode (e.g. `/bin/sh` as a shebang interpreter) no longer trigger "Text file busy" failures.
- **Output slicing EXDEV fallback** — hard-link failures during output slicing (e.g. across btrfs subvolumes) now transparently fall back to copy instead of aborting the build.  This is documented as a pitfall in `docs/dev/isolation-pitfalls.md`.

## [4.0.8] - 2026-05-05

### Fixed
- **`ETXTBSY` retry logic extended** — increased retry attempts from 5 to 8 and base delay from 20ms to 50ms to cover larger synchronization windows on certain kernels/filesystem configurations.
- **Build script write synchronization** — added `sync_all()` after writing `.wright_script.sh` to ensure inode metadata is fully persisted before execution, eliminating a race condition where the script file appeared busy to `execve`.

## [4.0.7] - 2026-05-05

### Breaking Changes
- **Removed `:default` magic string** — dependency references now use bare plan names (`openssl`) or explicit `plan:output` syntax (`llvm:clang`). The `:default` suffix is no longer recognized and will be rejected at parse time.

### Changed
- **Dependency reference parser** — introduced `DepRef` enum (`Wildcard` / `Specific`) to distinguish bare plan names from explicit output references. Bare plan names are preserved for future expansion to all outputs.

## [4.0.6] - 2026-05-05

### Breaking Changes
- **Multi-output slicing now enforces full coverage** — every staged file must be claimed by `[[output]]`, matched by an explicit `[[discard]]` rule, or claimed by an optional catch-all output. Unclaimed files now fail build/package slicing instead of being silently dropped.
- **Removed `[output]` table syntax** — explicit output metadata now uses `[[output]]` for both single-output and split-output plans. Omitted or empty `[[output]].name` defaults to the plan name.

### Added
- **Output name linting** — `wright lint` now rejects duplicate output names within a plan and name collisions between plan names and outputs across local plans.

## [4.0.5] - 2026-05-05

### Fixed
- **Relaxed isolation now mounts `/etc/ssl`** — Cargo and other tools relying on system CA certificates no longer fail with "SSL certificate problem: unable to get local issuer certificate" inside relaxed-isolation build stages.

## [4.0.4] - 2026-05-05

### Breaking Changes
- **`wright install` enforces plan revision consistency** — mixed-version outputs from the same plan are rejected before installation, and plan revision changes are refused when installed outputs from the old revision would remain outside the current install batch.

### Fixed
- **`wright apply --resume` no longer waits on its own database lock** — apply now reuses its open database handle when recording completed build tasks.
- **`wright apply` skips sysroot prewarming for non-isolated build plans** — plans whose lifecycle stages all use `isolation = "none"` no longer pay the global sysroot setup cost.
- **`wright apply` now aborts if stale plan outputs cannot be removed** — failed cleanup is no longer downgraded to a warning before installing new outputs.

## [4.0.3] - 2026-05-05

### Changed
- **Database: fixed `UNIQUE` constraint on `parts`** — `UNIQUE(plan_id, name)` allowed two plans to produce a part with the same name, which is incorrect because part names are globally unique identifiers. Replaced with `UNIQUE(name)` (migration 008).
- **Database: added `CHECK` constraint on `origin`** — `parts.origin` now enforces valid values at the database layer, not just the Rust layer.
- **Removed `DepType` enum** — the `dep_type` column on the `dependencies` table was always `'runtime'` (runtime deps are already isolated to that table; build/link deps use separate tables). The column, the `DepType` enum, and the `dep_type` field on the `Dependency` struct have all been removed (migration 008).
- **Typed transaction enums** — `record_transaction` and `update_transaction_status` now take `TransactionOperation` and `TransactionStatus` enums instead of raw `&str`. `TransactionRecord` fields are also typed. This eliminates a class of runtime bugs where typos in status/operation strings would silently produce incorrect state.
- **`get_dependents` return type simplified** — changed from `Vec<(String, String)>` to `Vec<String>`; the second element (dep_type) was always `"runtime"` and was ignored by all callers.
- **`remove_plan` error fixed** — previously returned `WrightError::PartNotFound` when a plan was not found; now returns `WrightError::DatabaseError` with a clear message.

## [4.0.2] - 2026-05-05

### Added
- `wright lint` now validates dependency references against local plans: each `plan:output` dependency must point to an existing local plan and an output declared by that plan.

### Changed
- **Removed strict plan version consistency check**: `ensure_plan_registered` no longer refuses to install when a plan's version changes. Instead, it updates the existing plan record in-place. This simplifies upgrades where an entire plan (all outputs) is being replaced.

### Fixed
- Documentation and CLI help now consistently describe the current build/package/install flow: `wright build` stages outputs, `wright package` or `wright build --package` creates archives, local part names resolve from `parts_dir`, and `wright prune --untracked` / `@assembly` workflows are no longer documented as current behavior.
- Dependency parsing now rejects malformed references such as missing outputs or constraints placed before the `:output` segment.
- Global `--db` is now honored by `wright build --clear-sessions`, `wright package` command locking, and `wright prune` instead of those paths always using `db_path` from config.
- Packaging now fails clearly when `parts_dir` cannot be created instead of silently writing archives to the current directory, which could make `wright apply` build successfully and then fail to find the produced archives.
- `wright remove --plan` now plans removals as a batch, so split outputs from the same plan do not block each other due to intra-plan dependencies.
- `wright install` now treats missing or version-mismatched `runtime_deps` as warnings instead of blocking archive installation. Runtime dependency edges are still recorded for queries and removal protection; plan `build_deps` and `link_deps` remain build-time constraints.
- Rollback journal recovery now runs before a new install or upgrade transaction is recorded, logs successful recovery as informational output, and successful installs now remove their journal.
- Successful `wright install` transactions now emit an `Installed <name>: <version-release>` completion log after commit.

## [4.0.1] - 2026-05-04

### Fixed
- **Fixed deadlock in multi-batch apply/build resume**: `execute_builds` loop failed to account for `session_completed` tasks (previously built in earlier batches), causing `finished_count` to exceed `build_set.len()` and the loop condition to never trigger. Additionally resolved a mutex lock-ordering deadlock between `completed`/`failed_set` and `in_progress`.

## [4.0.0] - 2026-05-04

### Breaking Changes
- **Removed `tools` dependency type**: plan-level `tools` field is removed entirely. Build-time toolchain dependencies are no longer explicitly declared — they are assumed to be present in the build environment. `mvp.toml` phase overrides no longer support `tools`.
- **Removed `tools` from database schema**: the `tools` column is dropped from the `plans` table and `.PARTINFO` serialization.

### Changed
- **`wright package` now re-slices outputs from staging**: when `outputs/` is missing, incomplete, or `--force` is passed, `wright package` regenerates `outputs/` from `staging/` using the current plan's `[[output]]` configuration before creating archives. This lets users tweak output patterns and re-package without a full rebuild. The fast path (reusing existing `outputs/`) still applies when everything is up-to-date.
- **Extracted `slice_outputs` from `build`**: the staging-to-outputs slicing logic is now a standalone `Builder::slice_outputs` method, eliminating duplication between `build` and `package`.
- **Improved `epoch` documentation**: added clear usage guidance — only needed when upstream changes versioning scheme (e.g. `2024.1` → `1.0.0`). Defaults to `0` and can be omitted for normal releases.

## [3.1.7] - 2026-05-04

### Changed
- **Renamed build variables**: `${PART_DIR}` renamed to `${STAGING_DIR}`, `${MAIN_PART_DIR}` renamed to `${MAIN_STAGING_DIR}`. This better reflects the directory semantics: build scripts write to a staging directory during the build, and the contents are later sliced into output parts. All documentation, tests, and example plans updated to use the new variable names.

## [3.1.6] - 2026-05-04

### Changed
- **Build directory reorganization**: build root layout changed from `output/` + `output-<name>/` to `staging/` + `outputs/default/` + `outputs/<name>/`. Build scripts write to `staging/` which is preserved after the build for inspection. Output slicing now uses hard-links instead of moves, so `staging/` remains intact while `outputs/` contains the sliced results.
- **`wright build` no longer packages by default**: use `--package` flag to also create `.wright.tar.zst` archives. New `wright package` command packages existing staging directories.

## [3.1.5] - 2026-05-04

### Fixed
- **`[output]` now supports `runtime_deps`**: single-output plans using `[output]` can declare `runtime_deps` just like `[[output]]` multi-output entries. Previously this was rejected with a parse error.
- **Documentation**: `docs/reference/writing-plans.md` corrected to reflect that `runtime_deps` is valid in both `[output]` and `[[output]]`.

## [3.1.4] - 2026-05-04

### Changed
- **Build/package separation**: `wright build` no longer automatically packages outputs. Use `--package` flag to also create `.wright.tar.zst` archives. New `wright package` command packages existing staging directories.
- **Removed ArchiveDb**: the local archive catalogue database (`archives.db`) is deleted entirely. `wright install/upgrade/sysupgrade` now scan `parts_dir` directly and read `.PARTINFO` from archives on demand.
- **Database path rename**: `installed_db_path` config key renamed to `db_path`. Default path changed from `/var/lib/wright/state/installed.db` to `/var/lib/wright/wright.db`.
- **Removed assemblies**: the `@assembly` target syntax and `assemblies_dir` config are removed. Plan lists can be passed directly as arguments or piped via stdin.
- **Prune simplification**: `--untracked` flag removed from `wright prune`. Only `--latest` (keep newest archive per name) remains.
- **Lock directory logic**: simplified to derive lock directory directly from DB parent (`/var/lib/wright/lock`).
- **Build directory reorganization**: build root layout changed from `output/` + `output-<name>/` to `staging/` + `outputs/default/` + `outputs/<name>/`. Build scripts write to `staging/` which is preserved after the build for inspection. Output slicing now uses hard-links instead of moves, so `staging/` remains intact while `outputs/` contains the sliced results.

### Migration Notes
- Move your database: `mv /var/lib/wright/state/installed.db /var/lib/wright/wright.db`
- Update config: replace `installed_db_path` with `db_path`, remove `archive_db_path`
- Remove assemblies directory if present (`/var/lib/wright/assemblies/`)
- `wright apply @base` becomes `wright apply plan1 plan2 plan3`

## [3.1.3] - 2026-05-04

### Changed
- **Multi-output catch-all is now optional**: plans using `[[output]]` no longer require a catch-all entry (an output with no `include`). When no catch-all is present, any files not claimed by explicit `include` patterns are silently discarded. This allows plans to split out only specific files and ignore the rest, rather than being forced to package leftovers into a catch-all part.
- **Documentation**: `docs/reference/writing-plans.md` and `docs/reference/build-mechanics.md` updated to clarify the three output modes (no output section, single-output metadata, multi-output) and the optional catch-all behavior.
- **Fixed broken plan files**: `llvm`, `rust`, and `dbus` plans were using `include = ["/.*"]` on non-catch-all outputs, which greedily captured all files and left nothing for subsequent outputs. These have been corrected with precise `include` patterns.

## [3.1.2] - 2026-05-04

### Changed
- **Flat dependency model**: `build` and `link` are now top-level fields in `plan.toml`. The `[dependencies]` section is removed entirely. `runtime_deps` is output-level only. Optional dependencies removed entirely.
- **Removed `optional_dependencies` table**: the database no longer tracks optional dependencies.
- **Documentation updates**: ADRs and all dependency-related documentation updated to reflect the flat model.
- **Code cleanup**: removed `Dependencies`, `PhaseDependencies`, and `OutputDependencies` structs; simplified manifest parsing and dependency collection across the codebase.

## [3.1.1] - 2026-05-03

### Changed
- **Multi-output plan syntax migration**: all multi-output plans in `/var/lib/wright/plans` migrated from `[output.xxx]` inline tables to `[[output]]` array-of-tables with explicit `name` fields.
- **Dependency separation in real plans**: `dbus`, `gcc`, `llvm`, `rust` plans updated to use output-level `runtime_deps` instead of plan-level `dependencies.runtime`.
- **Plan-level link consolidation**: `link` dependencies from individual outputs merged into the plan-level `[dependencies]` section.

## [3.1.0] - 2026-05-03

### Added
- **Plan-level lifecycle tracking**: `parts` table now records `plan_name` for every installed part. This enables plan-scoped cleanup: `wright apply` automatically removes old parts from the same plan before installing new ones, so a plan split into multiple sub-parts is replaced atomically.
- **Plan-scoped CLI operations**:
  - `wright list --plan <NAME>` lists all parts belonging to a specific plan.
  - `wright remove --plan <NAME...>` removes all parts from the given plans in one shot.
- **Bulk assume support**: `wright assume` now accepts `--file <PATH>` for bulk import and reads `name version` lines from stdin when piped. This simplifies bootstrap workflows that need to register dozens of externally-provided system packages.
- **Dedicated assumed-parts query**: `wright list --assumed` now uses a filtered SQL query instead of loading the entire part list into memory.
- **Security update guide**: new how-to document `docs/how-to/perform-security-updates.md` documents the required rebuild order for toolchain updates (binutils → gcc → glibc → linux-api-headers → linux → userland).

### Changed
- **Multi-output plan syntax**: the old `[output.xxx]` inline-table syntax is no longer supported. Multi-output plans must use `[[output]]` array-of-tables with explicit `name` fields. All tests and fixtures have been migrated.
- **Removed `wright system init`**: this command is redundant because every system command automatically runs pending database migrations on open. Keeping it caused confusion.
- **`remove` guards against assumed parts**: attempting to `wright remove` an externally-provided (assumed) part now prints a clear error message directing the user to `wright unassume` instead.

### Fixed
- **16 broken tests restored**:
  - Lock tests updated to match current error message wording (`"another wright process is already running"`).
  - `get_dependencies` SQL column alias corrected (`"name"` → `"depends_on"`).
  - 11 manifest tests migrated from `[output.xxx]` to `[[output]]` syntax.
  - Integration tests for nginx fixture and split build variables updated to the new output format.
- **`wright query` output**: now displays the `Plan` field when a part belongs to a plan.
- **`wright list --long`**: origin/version/plan columns are now properly aligned.

## [3.0.6] - 2026-05-03

### Added
- **Shell completions**: `build.rs` now generates bash, zsh, and fish completion scripts into `target/completions/` during build via `clap_complete`.
- **Optional version field**: `version` in `[plan]` metadata is now optional. Omitting it signals that the build has no clear static version (e.g. rolling releases or VCS builds). When absent, archive filenames omit the version segment (`name-release-arch.wright.tar.zst`).

### Changed
- **`wright list --long`**: now displays `-` for missing versions instead of malformed `name--release-arch` strings.
- **Version display formatting**: all version-release strings across install, upgrade, search, and prune output now format cleanly when version is absent (e.g. `name release` instead of `name -release`).

### Fixed
- **Dependency constraint handling**: empty versions now satisfy all dependency constraints instead of causing parse errors.

## [3.0.5] - 2026-05-02

### Changed
- **Removed `build --lint`**: the `--lint` flag has been removed from `wright build` in favor of the dedicated `wright lint` command. This enforces functional atomicity: `build` builds, `lint` validates.
- **Enhanced `wright lint`**: when targets are specified, `wright lint` now automatically performs full dependency graph analysis including cycle detection and MVP candidate identification.
- **Documentation restructured to Diátaxis**: all documentation has been reorganized into the Diátaxis framework (tutorials, how-to guides, reference, explanation, ADRs, and developer docs).
- **Extracted ADRs**: 8 Architecture Decision Records have been extracted from existing prose and placed under `docs/adr/`.

### Fixed
- Various documentation cross-references updated to match the new structure.

## [3.0.4] - 2026-04-24

### Fixed
- **Git Source `ref` Variable Substitution**: Git `[[sources]]` `ref` values (e.g. `ref = "v${VERSION}"`) are now correctly expanded during fetch and extract, instead of being passed literally to git.

## [3.0.3] - 2026-04-21

### Added
- **Stop-After Staging Builds**: Added `wright build --until-stage <NAME>` so full builds can stop after a chosen lifecycle stage while keeping staged output available for inspection.
- **Apply Resume Support**: Added `wright apply --resume [HASH]` so failed apply runs can continue from the same request scope without rebuilding already completed work.

### Changed
- **Unified Execution Sessions**: Replaced the old build-only session tracking with shared execution session tables used by both `build` and `apply`.
- **Resume Fingerprinting**: Resume hashes now include execution-plan details and plan file fingerprints instead of only the task name set, preventing unsafe cross-run reuse.

### Fixed
- **Resume Artifact Validation**: Build resume now reuses completed tasks only when the expected archived artifacts still exist, avoiding false skips after cleanup or partial loss.

## [3.0.2] - 2026-04-21

### Fixed
- **Migration Logging Noise**: Suppressed the unconditional `Running database migrations...` message unless there are actual pending migrations to apply.
- **Resolve Side Effects**: Stopped interactive `wright resolve` output from opening the installed database when it only needs static plan analysis.
- **System Init Output Ordering**: Moved `system-init` status lines onto the structured logging path so they no longer interleave awkwardly with migration logs.

## [3.0.1] - 2026-04-21

### Fixed
- **Migration Compatibility**: Made the initial SQL migrations idempotent so upgraded databases with pre-existing indices do not fail on `CREATE INDEX`.
- **SQLx Baseline Handling**: Corrected `final_migration.py` to register the initial `_sqlx_migrations` baseline instead of relying on `PRAGMA user_version`.
- **Migration Script Robustness**: Hardened `final_migration.py` to stream table copies in batches, avoid swallowing schema inspection errors, and replace target databases atomically after a successful migration.

## [3.0.0] - 2026-04-21

### Changed
- **Major Database Refactoring (Breaking)**: Migrated the entire database layer from hand-rolled SQL strings to a structured, async migration-based architecture using SQLx.
    - Consolidated database modules under `src/database/` with dedicated submodules for core, parts, files, and migrations.
    - Switched to standard `.sql` migration files located in `src/database/migrations/` for reliable schema evolution.
    - Improved database connection management with support for explicit locking and better error handling.
- **Archive System Integration**: Merged the previous archive/inventory database logic into the unified database architecture, providing a consistent API for both installed state and local archive catalogues.

### Added
- **Migration Tooling**: Introduced `final_migration.py` to automate the transition from 2.x database formats to the new 3.0 schema.
- **SQL Migration Support**: Added a robust migration runner that ensures databases are initialized with the correct V1 schema and `user_version`.

## [2.7.0] - 2026-04-20

### Added
- **Strongly-Typed Source Protocol**: Replaced untyped `[[sources]]` URIs with a structured, protocol-based format.
    - New `type = "http"`, `type = "git"`, and `type = "local"` variants provide per-protocol parameter validation.
    - Explicit `url`, `path`, `ref`, and `depth` fields replace the previous `git+https://...#ref` string parsing.
    - Automated migration script provided in `tools/migrate_sources.py`.


## [2.6.1] - 2026-04-20

### Added
- **Shallow Git Support**: Added `depth` field to `[[sources]]` for Git URIs, enabling faster downloads for large repositories.

### Changed
- **Git Performance Optimization**: 
    - Switched local repository clones to use **hardlinks** (shared object databases). This reduces extraction time and disk usage for large Git sources (like LLVM) by several gigabytes and minutes.
    - Improved fetch feedback with a dedicated \"indexing\" status to prevent appearing stuck during long post-download processing.

## [2.6.0] - 2026-04-20

### Changed
- **Physical Workspace Refactoring**: Renamed the default build root from `/var/tmp/wright-build` to **`/var/tmp/wright/workshop`** for a more thematic "craftsman" feel.
- **Directory Semantics**: Internal build directories have been renamed for better clarity:
    - `src/` $\rightarrow$ **`work/`** (host-side storage for `${WORKDIR}`)
    - `pkg/` $\rightarrow$ **`output/`** (host-side storage for `${PART_DIR}`)
    - `log/` $\rightarrow$ **`logs/`** (standardized plural naming)
- **Architecture**: Internal Rust structs (e.g. `BuildResult`) have been updated to align with the new naming scheme.

### Added
- **`extract_to` field**: Added `extract_to` to `[[sources]]` to force extraction/copying into a specific subdirectory under `${WORKDIR}`. **Note:** This does **not** strip or normalize any internal directory structure of the archive. If a tarball extracts into `project-1.0/`, using `extract_to = "source"` results in `source/project-1.0/`. Plan authors must still account for the archive's internal layout when writing `cd` commands in lifecycle scripts.

## [2.5.1] - 2026-04-20

### Changed
- **Removed `${BUILD_DIR}` (Breaking)**: The magic `${BUILD_DIR}` variable and its non-deterministic directory detection logic have been completely removed.
- **Explicit Navigation**: Scripts now always start at the root of `${WORKDIR}`. Developers must explicitly `cd` into subdirectories if needed.

### Added
- **Deterministic Sources**: Added `as` and `extract_to` fields to `[[sources]]`. 
    - `as`: Rename the downloaded file in the local cache.
    - `extract_to`: Force extraction/copying of a source into a specific subdirectory under `${WORKDIR}`, enabling 100% predictable paths in scripts.

## [2.5.0] - 2026-04-20

### Changed
- **Path Variable Refactoring (Breaking)**: Renamed `${SRC_DIR}` to **`${WORKDIR}`** throughout the system.
- **Simplified Directory Structure**: Merged `${FILES_DIR}` into **`${WORKDIR}`**. Non-archive source files are now copied directly into the root of the work directory.
- **Improved Scripting Experience**: Developers now use `${WORKDIR}` as the primary reference for all input files, reducing cognitive load.
- **Robust Path Matching**: Introduced path canonicalization in the resolver to ensure reliable target identification when using symlinks or relative paths.

### Fixed
- **Compilation Error**: Fixed a regression in `PlanManifest::validate` where the `isolation` field was incorrectly accessed on single-output plans.
- **Linter Accuracy**: Corrected the build set filtering logic to prevent explicit targets from being erroneously skipped during `apply --force`.

## [2.4.1] - 2026-04-20

### Added
- **`wright lint` command**: Introduced a dedicated subcommand for static validation of plan files. It performs deep structural and semantic checks (isolation levels, version formats, etc.) and reports clear errors with file paths.

### Changed
- **Strengthened Plan Validation**: Integrated mandatory `validate()` into the plan loading pipeline. Parsing errors are now immediately fatal, preventing invalid plans from being silently skipped or causing dependent failures.
- **Improved Path Robustness**: Resolution now uses path canonicalization to ensure consistent matching when plans are referenced via symlinks or relative paths.
- **Enhanced Error Messages**: Replaced generic "converged" messages with more actionable feedback when build targets are filtered.

## [2.4.0] - 2026-04-20

### Changed
- **Terminology**: Renamed the namespace-based execution environment from `dockyard` to `isolation` throughout the codebase, documentation, and configuration.
- **Configuration**: Updated the `plan.toml` schema to use `isolation = "..."` instead of `dockyard`.
- **Validation**: Hardened isolation level parsing. Invalid values for the `isolation` field (e.g. `relax` instead of `relaxed`) now cause an immediate build error instead of silently falling back to `strict`.

## [2.3.5] - 2026-04-20

### Changed
- **Build logging**: Stage log files (e.g. `compile.log`) are now written in real time during execution. The log file is created before the stage starts and subprocess stdout is streamed into it immediately, making `tail -f <work_dir>/<name>-<version>/log/compile.log` usable while a build is in progress. Stderr and the exit code/duration footer are appended after the stage completes.

## [2.3.4] - 2026-04-19

### Changed
- **Architecture**: Split the monolithic `system.rs` command handler into a modular `system/` directory with dedicated submodules (`apply`, `install`, `list`, `doctor`).
- **Configuration**: Migrated to `figment` for configuration parsing, enabling robust multi-layer TOML merging and support for environment variable overrides (`WRIGHT_*`).
- **Transactions**: Redesigned the rollback journal format to use robust JSON Lines (`serde_json`), eliminating fragile manual escaping logic and improving resilience against special characters in filenames.
- **Transactions**: Extracted DAG (Directed Acyclic Graph) dependency sorting into an isolated `transaction::dag` module.
- **Testing**: Introduced the `TestPartBuilder` builder pattern for generating unit test fixtures, significantly improving test readability and maintainability.


## [2.3.3] - 2026-04-17

### Fixed
- **Local Dependency Resolution**: Fixed an issue where `wright apply` failed to resolve dependencies that were located in the current working directory. The local resolver now consistently includes the current directory in its search paths for both plans and parts.

## [2.3.2] - 2026-04-17

### Fixed
- **ETXTBSY on cross-device installs**: Added an explicit `unlink` before `copy` when falling back to cross-device file installation. This prevents "Text file busy" errors when updating a running executable (like `bash`) where the staging and target directories are on different filesystems.

## [2.3.1] - 2026-04-15

### Changed
- **Terminology & Naming**: Renamed the `inventory` concept and directory to `archive` (e.g., `inventory_db_path` config was renamed to `archive_db_path`, and `InventoryDb` to `ArchiveDb`).
- **Database Optimization**: Cleaned up the `ArchiveDb` schema by removing unused `INSERT` statements for `provides`, `conflicts`, and `replaces` to improve execution performance. The tables remain in the schema for backward compatibility and future expansion.
- **Documentation**: Added comprehensive `docs/database.md` to explain the dual-database architecture (`installed.db` vs `archives.db`).
- **Chores**: Resolved minor Clippy warnings (`module_inception` and `needless_borrows_for_generic_args`).

## [2.3.0] - 2026-04-15

### Changed
- **Removed build-result cache**: eliminated `cache_dir/builds/` — the compressed per-part artifact cache that stored `pkg/` and `log/` snapshots keyed by build hash. Parts are already persisted as `.wright.tar.zst` files and installed into the database; the intermediate cache served no additional purpose.
- **`source_dir` replaces `cache_dir`**: the `cache_dir` config field is renamed to `source_dir` (default `/var/lib/wright/sources`), removing the now-redundant `cache/sources/` nesting.
- **Dedicated staging directory**: install and upgrade transactions now use `/var/lib/wright/staging/` for temporary extraction, replacing the previous behaviour of deriving the staging path from the part file location (which polluted `/var/lib/wright/` with `wright-stage-*` directories on crash).

## [2.2.0] - 2026-04-14

### Changed
- **`apply` default convergence policy**: `wright apply` now defaults to `--match=outdated`, so plan-driven runs naturally cover first installs, upgrades, and missing/outdated dependencies in one command.
- **`apply` no-op behavior**: when requested targets already match the current plan state under the selected policy, `wright apply` now exits successfully instead of surfacing a confusing empty-build error.
- **CLI/docs alignment**: `--match` is now the primary flag name for resolve/apply match policies, with documentation updated to present `apply` as Wright's natural plan-driven install/upgrade/dependency combo workflow.
- **Plan metadata variable cleanup**: removed the legacy `${PART_NAME}` / `${PART_VERSION}` / `${PART_RELEASE}` / `${PART_ARCH}` aliases in favor of `${NAME}` / `${VERSION}` / `${RELEASE}` / `${ARCH}`.
- **Plan authoring docs refresh**: updated plan-writing docs, examples, and fixtures to prefer `${BUILD_DIR}` plus the shorter metadata variable names.
- **System plan tree migration**: migrated the maintained `/var/lib/wright/plans` tree away from the old `PART_*` metadata variables.

### Fixed
- **Split-output variable context**: `${MAIN_PART_NAME}` and `${MAIN_PART_DIR}` are now documented and consistently available for split-output fabricate scripts.

## [2.1.9] - 2026-04-13

### Fixed
- **`apply --force` target preservation**: `wright apply --force` now keeps explicitly requested installed targets in the apply build set, so force-rebuild runs no longer collapse into `No targets specified to build.` under the default `missing` match policy.

## [2.1.8] - 2026-04-13

### Changed
- **`apply` smart defaults restored**: `wright apply` now expands missing dependency plans by default, so source-first maintenance runs can converge without an extra manual resolve step.
- **Apply docs refresh**: updated the apply design notes, usage guide, assemblies docs, and related references to match the current default dependency-expansion behavior.
- **CLI/docs cleanup**: removed stale references to legacy `--deps=sync`/`--print-archives` syntax and aligned command examples with the current `--match` and `--print-parts` interfaces.

## [2.1.7] - 2026-04-13

### Changed
- **State-path rename**: renamed the default installed-state and archive-inventory databases to `/var/lib/wright/state/installed.db` and `/var/lib/wright/state/archives.db`, keeping lock files under `/var/lib/wright/lock/`.
- **Part-store naming cleanup**: renamed the user-facing `components_dir` configuration to `parts_dir` and updated command code, examples, and documentation accordingly.
- **Docs refresh**: added assembly-writing links to the main docs entry points and refreshed related architecture, usage, logging, and troubleshooting references.

## [2.1.6] - 2026-04-13

### Changed
- **Compact diversion logging**: Warning logs for file diversion during `install` and `upgrade` are now aligned with the overall logging style and automatically abbreviate long file paths to improve readability.

## [2.1.5] - 2026-04-13

### Added
- **File diversion**: Wright now automatically resolves file conflicts during `install` and `upgrade` by diverting the original files to `.wright-diverted` rather than aborting. Diverted files are safely restored when the shadowing part is removed.

### Changed
- **Scoped fetch logging**: Source fetch logs are now consistently scoped to their respective plans (e.g., `[gdb] Fetched ...`) for clearer progress output during concurrent builds.

## [2.1.4] - 2026-04-12

### Changed
- **Removed user-configurable build concurrency**: Wright no longer supports `[build].isolations` or `wright build --isolations`; build task parallelism is now selected automatically from the usable CPU budget.
- **Removed global compiler-flag config**: Wright no longer supports `[build].cflags` or `[build].cxxflags`; compiler flags should now be set per plan, per stage, or via the invoking environment.

## [2.1.3] - 2026-04-12

### Changed
- **`apply --force` semantics**: `wright apply --force` now performs a clean rebuild across the apply pipeline by clearing each plan's build workspace and build cache before rebuilding, while still reusing the source download cache.

## [2.1.2] - 2026-04-12

### Changed
- **CLI Refactor**: Renamed `apply --force-build` to `apply --force` (`-f`) and consolidated the `force` behavior to trigger both a forced rebuild and a forced re-installation.

## [2.1.1] - 2026-04-12

### Changed
- **CLI/API Refactor**: Finalized API refinement for `apply` and `resolve` commands:
  - Replaced ambiguous rebuild/filter flags with a explicit `--match` flag (supporting `missing`, `outdated`, `installed`, `all`) to provide total control over installation state selection.
  - Standardized reverse dependency flag to `--rdeps`.
  - Removed all implicit default behaviors in `apply` to ensure strict, explicit user control.

## [2.1.0] - 2026-04-12

### Fixed
- **Pipe-safe verbose build output**: `wright build --print-parts` now keeps stdout reserved for part paths even under `-v`, while live subprocess output is mirrored to stderr so `... | wright install` pipelines remain observable and machine-safe.

## [2.0.3] - 2026-04-11

### Changed
- **Build CLI/doc alignment**: cleaned up the unified `wright` build command layout across the codebase and refreshed the associated documentation and examples.
- **`resolve` flag rename**: renamed `--self` to `--include-targets` (`-s`) so the option more clearly describes including the listed targets in resolve output.

### Added
- **`apply` design notes**: added `docs/apply-design.md` to document how `wright apply` chooses build scope and keeps rebuild pressure separate from install behavior.

## [2.0.2] - 2026-04-11

### Changed
- **Flattened CLI layout**: lifted `resolve`, `check`, `fetch`, `checksum`, and `prune` out of nested command groups, and converted build-only validation/fetch/checksum flows into `build` flags.
- **Unified lock API**: consolidated named-lock and DB-lock acquisition behind a single `acquire_lock` interface with explicit lock identity and mode types.

### Added
- **`apply --dry-run`**: `wright apply` now supports `--dry-run` / `-n` to preview the build and install plan without making changes.

### Fixed
- **`apply` planning and failure handling**: removed duplicate explicit target resolution, isolated `:bootstrap` suffix handling, delayed DB opening in the apply path, and report already-installed parts when a partial apply fails.

## [2.0.1] - 2026-04-11

### Changed
- **Merged `wbuild` into `wright`**: the standalone `wbuild` binary has been removed. All build, plan, and inventory management commands are now subcommands of the unified `wright` CLI tool.
- **Refactored CLI architecture**: adopted a Thin Binary + Command Dispatcher pattern. The `wright` entry point is now a lightweight wrapper that dispatches to encapsulated command handlers, improving maintainability and testability.
- **Unified man pages**: the build process now generates a single set of hierarchical man pages for the integrated `wright` tool.

### Fixed
- **Compiler warnings**: eliminated all unused imports and type-mapping warnings introduced during the CLI consolidation.

## [2.0.0] - 2026-04-11

### Changed
- **Inventory module replaces `wrepo`**: the `wrepo` binary and `src/repo/` module have been removed in favour of a new `src/inventory/` module that manages the local part database. The tool set is now two binaries: `wbuild` and `wright`.
- **Simplified `ResolveOptions`**: the `install` field has been removed from `ResolveOptions`; all dependency types are now always expanded, removing a source of inconsistent resolve behaviour.

### Fixed
- **`apply` self-deadlock**: `apply` now opens a fresh DB connection per batch instead of holding the main handle across `resolve_build_set`, which previously caused a deadlock on `parts.db.lock`.
- **Tracing message capitalisation**: `INFO`/`DEBUG` messages now consistently use sentence case throughout.

### Added
- **Stdin support for `apply` and `install`**: both commands now accept targets/parts piped from stdin, enabling workflows like `wbuild resolve neovim --self | wright apply`.

## [1.12.5] - 2026-04-09

### Fixed
- **Local source cache refresh**: local files (patches, config files) are now always re-copied to the source cache on each fetch instead of being skipped when the cache entry already exists. This ensures that adding or modifying a patch in the plan directory is picked up correctly after `--clean`.

## [1.12.4] - 2026-04-08

### Fixed
- **Download retries**: HTTP(S) downloads now retry up to 3 times on transient network errors (e.g. `request or response body error`), preventing spurious failures when fetching large packages like sqlite.

## [1.12.3] - 2026-04-08

### Performance
- **Remove performance**: `wright remove` now uses batch DB queries for file-owner checks instead of one query per file, and adds an index on `files(path)`. For large packages like texlive-texmf (~300k files), this reduces removal time from minutes to seconds.

## [1.12.2] - 2026-04-08

### Performance
- **Install conflict checks**: `wright install` and `wbuild run -i` now batch file-owner lookups during install instead of querying SQLite once per file, reducing install-time database overhead for very large parts.

### Changes
- **Fixed lock-file layout**: database locks now use stable files under `/var/lib/wright/lock/` (for example `parts.db.lock` and `repo.db.lock`) and rely on `flock(2)` lifetime instead of creating and deleting transient lock files beside the databases.
- **Install and upgrade diagnostics**: `-v` now emits debug timing for part extraction, file scanning, owner checks, filesystem writes, database updates, hooks, and total install/upgrade time.
- **Log wording cleanup**: install and upgrade `INFO` messages now use natural sentence order (for example `Installing texlive-texmf: 252553 files`) for easier reading.

## [1.12.1] - 2026-04-08

### Performance
- **Upgrade performance**: conflict check and old-file owner lookup during `wright upgrade` now use batch DB queries (up to 999 paths per round-trip) instead of one query per file, reducing ~33000 SQLite operations to ~34 for large packages like go (16681 files).

## [1.12.0] - 2026-04-08

### Performance
- **Install performance**: part SHA-256 is now computed in a single streaming pass during extraction, eliminating a full re-read of the part after install.
- **Same-filesystem staging**: staging temp dir is placed under the wright data dir (same filesystem as `/`) so `rename(2)` replaces read+write copy during file installation; falls back to copy on cross-device installs.
- **Parallel file operations**: `collect_file_entries` and `copy_files_to_root` now process files in parallel with rayon while preserving serial directory creation and rollback safety.

## [1.11.8] - 2026-04-08

### Fixed
- **Symlink install over directory**: fix install failure when a part's symlink destination already exists as a real directory on the host (`Is a directory` error).

## [1.11.7] - 2026-04-07

### Fixed
- **Isolation DNS resolution**: Fix dangling `/etc/resolv.conf` symlink issue in isolation by ensuring essential `/etc` files are properly bind-mounted after `/run` is mounted, supporting systems using `systemd-resolved` with `xray-tproxy`.

## [1.11.6] - 2026-04-07

### Changes
- **Simplified `-i` install flow**: `wbuild run -i` now installs completed packages directly to host `/` between build waves, matching the behavior of `wright install`. Removes the session-local overlay sysroot and staged package database introduced in 1.11.4–1.11.5. This eliminates the `isolation = "none"` incompatibility and makes `-i` work consistently across all isolation levels.

## [1.11.5] - 2026-04-04

### Changes
- **Session-root native install stabilization**: `wbuild run -i` now stages native isolation builds against the session root and commits them to the host only after the build graph succeeds, avoiding live-root mutation during parallel construction.
- **Install hook timing cleanup**: package install and upgrade hooks are deferred until the final host-root commit instead of running inside the staging sysroot.
- **Scheduling summary clarity**: `wbuild run` now reports dependency-wave batches (`Scheduling batch N ...`) rather than misleading topological depth values.
- **Regression coverage and docs sync**: add isolation shebang execution regression tests and update the architecture, CLI, cookbook, usage, plan-writing, and design docs to match the current session-root behavior.

## [1.11.4] - 2026-04-03

### Changes
- **Wave-based scheduling summaries**: `wbuild run` now prints dependency-wave batches (`Scheduling batch N ...`) instead of topological-depth annotations, avoiding confusion with `wbuild resolve --depth`.
- **Session sysroot installs**: `wbuild run -i` now builds against a session-local overlay root and staged package database, then commits all successful outputs to the host root at the end. This prevents build sandboxes from observing a live host root that is being mutated by concurrent auto-installation.
- **Deferred install hooks during staging**: when `wbuild run -i` stages packages into the session root, package install/upgrade hooks are deferred until the final host-root commit instead of running inside the staging sysroot.

## [1.11.3] - 2026-03-25

### Changes
- **Pipe-friendly `wright list`**: print only part names by default for easy piping; add `-l`/`--long` flag to show origin, version, release, and arch.
- **`wright mark` command**: change a part's install origin between `manual` and `dependency`, enabling flexible orphan cleanup workflows.

## [1.11.2] - 2026-03-23

### Changes
- **Unified source fetch UI**: align HTTP, `git+`, and local-file source fetch progress under one shared presentation model with consistent prefixes, progress styles, and completion messages.
- **Progress cleanup**: clear completed source-transfer progress bars before later lifecycle stages so stale network-fetch lines do not remain visible under `compile`.

## [1.11.1] - 2026-03-23

### Changes
- **Core module refactor**: split oversized transaction, builder orchestrator, manifest, and database modules into focused submodules while preserving the existing public API.
- **Validation coverage**: run the full library and integration test suites after the refactor to confirm build, install, query, and verification flows still behave correctly.
- **Design spec sync**: update the technical design document to describe the current source module layout.

## [1.11.0] - 2026-03-21

### Changes
- **`wbuild resolve` pipeline**: dependency expansion (`--deps`, `--deps=sync`, `--deps=all`) is now performed by `wbuild resolve` and piped into `wbuild run`, replacing the previous `wbuild run --deps` interface. This enables `wbuild resolve ... | sudo wbuild run ...` workflows where resolution runs unprivileged.
- **Unified database path**: non-root users now default to the system database (`/var/lib/wright/db/parts.db`) so that resolve and build pipelines across privilege boundaries consult the same installation state. Per-user overrides via config are still supported.
- **Multi-isolation progress spinners**: parallel builds now display per-isolation progress spinners showing the current lifecycle stage, replacing interleaved log lines.
- **Wave-based transitive rebuild expansion**: fix `expand_rebuild_deps` to collect each depth level into a separate wave, preventing packages added at the current depth from triggering further expansion within the same iteration.

## [1.10.1] - 2026-03-21

### Changes
- **Database lock retry**: replace immediate-fail `flock` with retry loop (exponential backoff from 50ms to 1s, 30s timeout) so parallel build tasks queue for the database lock instead of failing.
- **Documentation refresh**: update Origin terminology (`explicit`→`manual`, add `build` tier), document `--skip-check` and `--clear-sessions` flags, fix stale commands and config fields in design-spec.

## [1.10.0] - 2026-03-21

### Breaking Changes
- **Origin enum replaces install_reason**: the `install_reason` database column and field have been replaced by a typed `Origin` enum with three variants: `manual` (user ran `wright install`), `build` (installed via `wbuild -i`), and `dependency` (auto-resolved). The DB column is renamed from `install_reason` to `origin`. Run `tools/migrate_origin.py` to migrate existing databases.

### Changes
- **Promotion rules**: origin can only be promoted upward (`dependency → build → manual`), never downgraded. `wbuild -i` no longer overwrites a `manual` origin.
- **`wbuild run --resume`**: add `--resume` flag to skip parts that were already successfully built and installed in a previous session.

## [1.9.0] - 2026-03-21

### Breaking Changes
- **Merge `wbuild deps` into `wbuild resolve --tree`**: the `wbuild deps` subcommand has been removed. Use `wbuild resolve <TARGET> --tree` (with optional `--depth=<N>`) for static dependency tree visualization from hold-tree `plan.toml` files. The `--tree` flag is incompatible with `--self`, `--deps`, and `--dependents`.

## [1.8.3] - 2026-03-21

### Changes
- **Log style unification**: remove bracket labels from all log output, use lowercase natural-language action labels (`build`, `relink`, `rebuild`, `build:mvp`, `build:full`) with depth annotations in the scheduling plan.
- **SendError panic fix**: gracefully handle dropped channel receiver when a build fails, preventing worker thread panics on early exit.

## [1.8.2] - 2026-03-21

### Changes
- **Construction Plan logging cleanup**: unify plan labels around scheduled actions (`[BUILD]`, `[RELINK]`, `[REBUILD]`, `[BUILD:MVP]`, `[BUILD:FULL]`) and present the plan in stable dependency order.
- **Build log wording alignment**: separate explanatory `INFO` logs from the plan summary so dependency expansion, cycle resolution, and MVP execution messages use consistent scheduling language.

## [1.8.1] - 2026-03-21

### Changes
- **MVP documentation and messaging**: update error messages, CLI help, and docs to mention sibling `mvp.toml` as an alternative to inline `[mvp.dependencies]` for declaring acyclic MVP dependency sets.

## [1.8.0] - 2026-03-18

### Breaking Changes
- **Part relations moved to output level**: `[relations]` section removed. `replaces`, `conflicts`, and `provides` are now declared per-output in `[output]` (main part) or `[output.<name>]` (sub-part). This enables multi-output plans where each sub-part declares its own relations independently.
- **Legacy compatibility code removed**: historical rejection tests and special-case error messages for obsolete syntax (`[lifecycle.part]`, `[split.*]`, `[install_scripts]`, `[backup]`, relations in `[dependencies]`) have been removed. Invalid fields are still rejected by `deny_unknown_fields`.

## [1.7.10] - 2026-03-18

### Changes
- **part metadata completeness**: preserve build dependency metadata in generated parts for dependent tooling and inspection.
- **Docs sync**: update dependency and build documentation to reflect the partd build-dependency metadata behavior.

## [1.7.9] - 2026-03-18

### Changes
- **Build dependency expansion rework**: restructure `wbuild`'s dependency expansion flow for clearer behavior and maintenance.
- **Release sync**: roll forward package metadata and changelog for the latest builder changes.

## [1.7.8] - 2026-03-18

### Changes
- **CLI and docs clarification**: update command help and documentation to better explain dependency behavior and tool boundaries.
- **Build workflow wording cleanup**: align `wbuild` scope descriptions across CLI help and guides.

## [1.7.7] - 2026-03-18

### Changes
- **`wbuild` dependency scope controls**: refine dependency expansion and scope behavior for `wbuild run` and `wbuild deps`.
- **CLI documentation sync**: update usage and dependency reference docs to match the latest build-scope behavior.

## [1.7.6] - 2026-03-18

### Changes
- **Repository source configuration**: refine source handling and related defaults across repository resolution paths.
- **Docs and config sync**: update configuration and repository docs to match the latest source configuration behavior.

## [1.7.5] - 2026-03-18

### Changes
- **Installed DB migration tooling**: add a migration helper for installed database transitions.
- **Builder dependency cleanup**: refine staged `wbuild` dependency handling around the installed DB migration work.

## [1.7.4] - 2026-03-18

### Changes
- **`wbuild deps` summary improvements**: plan dependency output now reports repeated nodes separately from true dependency cycles.
- **Dependency graph tuning**: staged `wbuild` dependency expansion behavior was refined for clearer build-graph handling.

## [1.7.3] - 2026-03-18

### Changes
- **Dependency inspection clarity**: `wbuild deps` now clearly identifies plan-manifest output, while `wright deps` clearly identifies installed-database output.
- **CLI surface refactor**: command help and output were tightened across `wright`, `wbuild`, and `wrepo` to better match each tool's scope.
- **Documentation refresh**: CLI and workflow documentation were updated to reflect the current dependency, repository, and tool-boundary model.

## [1.7.2] - 2026-03-15

### Changes
- **Repository metadata moved to SQLite**: `wrepo` now stores repository metadata in `/var/lib/wright/repo/repo.db` by default, and creates the directory automatically if it does not exist.
- **Resolvers now prefer `wbuild` package metadata**: package resolution reads `.PARTINFO` metadata produced by `wbuild` and registered in the repo database, rather than treating the plan tree as a repository source.
- **`wbuild` now auto-registers built parts**: newly created `.wright.tar.zst` packages are added to the repo database immediately after a successful build; `wrepo sync` remains available for importing pre-existing parts.

### Documentation
- Update repository and CLI docs to describe the SQLite-backed repository catalog and binary-only `wrepo source` workflow.

## [1.7.1] - 2026-03-15

### Features
- **`--version` flag**: `wright`, `wbuild`, and `wrepo` now support `--version` / `-V` to display the version from Cargo.toml.
- **Git fetch progress bar**: replace multi-line log output during `git+` source fetches with a single-line indicatif progress bar, matching the HTTP download experience.

## [1.7.0] - 2026-03-15

### Breaking Changes
- **New `wrepo` binary**: repository management is now handled by a dedicated `wrepo` tool. The following commands have been removed from `wright` and `wbuild`:
  - `wright repo sync/list/remove` → `wrepo sync/list/remove`
  - `wright source add/remove/list` → `wrepo source add/remove/list`
  - `wright sync` → removed (`wrepo sync` prints stats after indexing)
  - `wright search --available` → `wrepo search` (`wright search` now only searches installed packages)
  - `wbuild index` → `wrepo sync` (eliminates duplication)

### Features
- **Three-tool architecture**: each binary now has a single clear responsibility:
  - `wbuild` — package constructor (plan.toml → .wright.tar.zst)
  - `wrepo` — repository manager (indexing, searching, source configuration)
  - `wright` — system administrator (install, remove, upgrade, query)
- **`wrepo sync` defaults to `parts_dir`**: no directory argument needed for the common case (`wrepo sync` indexes `/var/lib/wright/parts` by default)

### Documentation
- Rewrite usage.md with tool-by-tool structure, coordination workflows, and boundary summary table
- Rewrite architecture.md with three-binary diagram, module ownership matrix, and cross-tool coordination section
- Update getting-started.md with three-binary install instructions and `wrepo sync` workflow
- Update cli-reference.md with `wrepo` as a top-level section
- Update repositories.md for `wrepo` commands throughout

## [1.6.1] - 2026-03-15

### Features
- **Local repository management**: add `wright repo sync/list/remove` commands. `wright repo sync <dir>` generates the repository index directly from wright, replacing the need for `wbuild index` in the typical workflow. `wright repo list [name]` shows all available versions with `[installed]` markers. `wright repo remove` removes index entries with optional `--purge` to delete part files.
- **Name-based upgrades**: `wright upgrade` now accepts package names in addition to file paths. The resolver finds the latest version from all configured sources. Use `--version` to target a specific version (enables downgrades).
- **Multi-version resolver**: `resolve_all()` returns all available versions of a part across sources, with `pick_latest()` and `pick_version()` helpers.

### Fixes
- **install_reason tracking for wbuild**: `wbuild run -i` now correctly marks user-specified targets as `explicit` and auto-resolved dependencies as `dependency`. Previously all packages were marked `explicit`.
- **Upgrade preserves install_reason**: upgrading a package via `wright upgrade` or `wbuild run -icf` no longer changes its install reason. Only `wright install` promotes a dependency to explicit — this is the only command that expresses intent to "own" a package.
- **sysupgrade version comparison**: fix naive version comparison to use proper epoch → version → release ordering, and pick the latest from all available versions instead of the first match.

### Documentation
- Update cli-reference, repositories, usage, and design-spec docs to reflect new commands and install_reason semantics.
- Sync database schema documentation in design-spec with actual schema (add epoch, assumed, install_scripts, install_reason columns; add optional_dependencies, provides, conflicts, shadowed_files tables).

## [1.6.0] - 2026-03-12

### Breaking Changes
- Remove support for legacy plan schemas. Plans now use top-level package metadata plus `[hooks]`, `[output]`, and `[output.<name>]`; output metadata is no longer embedded in `[lifecycle.fabricate]`.

### Features
- Add optional sibling `mvp.toml` support as a restricted MVP overlay for `plan.toml`. The overlay only accepts MVP dependency and lifecycle override fields.

### Changes
- Simplify plan manifests by moving install/remove hooks out of `lifecycle` and keeping `[lifecycle.fabricate]` as the final build-stage script only.
- Update fixtures, tests, and documentation to match the new manifest layout and recommended `plan.toml` + `mvp.toml` naming.

## [1.5.4] - 2026-03-11

### Changes
- Remove the unused `strip` option from plan and global config parsing, and reject stale keys instead of silently accepting them.
- Drop compatibility-only support for legacy package metadata and hook formats; packages now use `.PARTINFO` and `.HOOKS` only.
- Remove old `PKG_*` build variable aliases and rely on the current `PART_*` / `WRIGHT_BUILD_PHASE` interface.

## [1.5.3] - 2026-03-08

### Performance
- **Streaming output capture**: build output is now streamed to temp files instead of accumulated in memory. Log files are assembled via `io::copy`. Reduces peak memory usage and pipe backpressure during large compilations.

## [1.5.2] - 2026-03-08

### Features
- **Incremental builds**: the source tree (`src/`) is now preserved across builds when the build key is unchanged, skipping fetch/verify/extract. Plans that support incremental compilation (e.g. `make` without `make clean`) benefit from significantly faster rebuilds. Use `--clean` to force a full re-extraction.

### Changes
- Clarify the `compile: serialized` log message to `compile: one-at-a-time across isolations` to avoid implying single-threaded compilation.

## [1.5.1] - 2026-03-08

### Changes
- **Rename "container" to "kit"**: package groupings for `wright install @name` are now called "kits" to avoid confusion with Docker/OCI containers. Config field `containers_dir` → `kits_dir`, TOML syntax `[[container]]` → `[[kit]]`, default path `/var/lib/wright/containers/` → `/var/lib/wright/kits/`.
- **Rename `hold_dir` to `plan_dir`** in builder internals for clarity.
- **Rename the plan output schema to fabricate**: plans now use `[lifecycle.fabricate]` and `[lifecycle.fabricate.<name>]` for final output metadata and split outputs, with `fabricate` also serving as the final lifecycle phase.
- **Builds no longer default to `/tmp`**: the default `build_dir` is now `/var/tmp/wright-build`, and isolation overlay/root scratch directories live under the active build root instead of hardcoded `/tmp`.

### Fixes
- Isolation temporary directories are cleaned up from the build root after each build, preventing stale accumulation in global `/tmp`.

## [1.4.1] - 2026-03-07

### Features
- Built-in `.zip` part extraction using the pure-Rust `zip` crate — no external `unzip` tool required. Includes path traversal protection and Unix permission preservation.

## [1.4.0] - 2026-03-06

### Features
- **Kits**: new package grouping concept for `wright install @name`. Kits group packages (distinct from assemblies which group plans). One file per kit in `kits_dir`, filename is the kit name.
- **Repository management**: `wright source add/remove/list` commands to manage `repos.toml` without manual editing.
- **Repository indexing**: `wbuild index [PATH]` generates `wright.index.toml` from built packages for fast name-based resolution. Resolver uses the index when available, falls back to part scanning.
- **Repository sync**: `wright sync` reports available packages from all indexed sources.
- **Available package search**: `wright search --available` (`-a`) searches indexed repos, showing `[installed]` tags for packages already on the system.
- **Flexible install targets**: `wright install` now accepts `.wright.tar.zst` file paths, package names (resolved from sources), and `@kit` references.
- **Skip installed packages**: `wbuild run -i` automatically skips packages already installed on the system. Use `--force` to rebuild anyway.
- New `docs/repositories.md` guide covering local repo creation, source management, indexing, and workflows.

### Changes
- **Assembly format**: one file per assembly (filename = assembly name), consistent with kits. Removed unused `AssembliesConfig::load()` single-file method.
- **Assemblies dir** default moved from `/etc/wright/assemblies` to `/var/lib/wright/assemblies` (data, not config).
- Assemblies and kits are documented as **non-dependent, combinatory groupings** — membership implies no dependency relationship. Multiple groups combine freely with deduplication.

## [1.3.1] - 2026-03-04

### Features
- Restructure `[sources]` from positional `uris`/`sha256` arrays to `[[sources]]` array-of-tables. Each source entry is now self-contained with `uri` and `sha256` fields.
- New `[relations]` section for `replaces`, `conflicts`, and `provides` — moved out of `[dependencies]` where they did not belong.
- Add `epoch` field to `[plan]` metadata (default 0). Epoch overrides version comparison for version scheme changes. Included in part filename only when non-zero.
- Add `pre_install` hook — executed before file extraction during install and upgrade.
- Document `git+` URI format for cloning git repositories as sources (`git+https://...#tag`).
- Backward compatibility: old `[sources]`/`[dependencies]` relations syntax auto-converts with deprecation warnings. Mixing old and new syntax in the same file is rejected with a clear error.
- Migration script (`scripts/migrate-plans.py`) for batch-converting plan.toml files to the new schema.

## [1.3.0] - 2026-03-04

### Breaking Changes
- `[lifecycle.package]` (file install stage) renamed to `[lifecycle.staging]`. The default pipeline is now: `fetch → verify → extract → prepare → configure → compile → check → staging → fabricate`.
- `[split.<name>]` replaced by `[lifecycle.package.<name>]` (multi-package mode). All sub-packages including the main package must be explicitly declared.
- `[install_scripts]` and `[backup]` top-level sections replaced by `[lifecycle.package]` with `hooks.*` fields and `backup = [...]` (single-package mode), or per-sub-package fields in multi-package mode.
- `post_package` lifecycle stage removed.
- Package hook metadata file changed from `.INSTALL` (ini) to `.HOOKS` (TOML) inside `.wright.tar.zst` parts.

### Features
- New `[lifecycle.package]` section for single-package output declarations (hooks + backup).
- New `[lifecycle.package.<name>]` syntax for multi-package output, replacing `[split]`. Sub-packages support `description`, `version`, `release`, `arch`, `license`, `dependencies`, `script`, `hooks`, and `backup` fields.
- Single-package and multi-package modes are mutually exclusive with a clear error on conflict.
- Add `post_remove` hook support — executed after file removal during `wright remove`.
- Structured `.HOOKS` TOML format for hook storage in parts and database, replacing the `.INSTALL` ini format.
- Backward compatibility: old `[split]`/`[install_scripts]`/`[backup]` syntax auto-converts with deprecation warnings. Old `.INSTALL` ini in parts and database is transparently parsed via fallback.

## [1.2.8] - 2026-03-03

### Features
- Track install reason (`explicit` vs `dependency`) for each package. User-specified packages are marked `explicit`; dependencies resolved automatically during `wright install` are marked `dependency`. Existing packages default to `explicit` after migration.
- Add `wright remove --cascade` (`-c`) to automatically remove orphan dependencies — auto-installed packages that are no longer needed by any other installed package. Orphans are removed in leaf-first order.
- Add `wright list --orphans` (`-o`) to show auto-installed dependencies that no longer have any installed dependents.
- Explicitly installing a package that was previously pulled in as a dependency promotes it to `explicit`, protecting it from cascade removal.

## [1.2.7] - 2026-03-02

### Features
- Add `wright assume <name> <version>` to register externally-provided packages so dependency checks treat them as satisfied. Intended for bootstrapping scenarios where core packages (glibc, gcc, etc.) already exist but were not installed through wright. Assumed packages display with an `[external]` tag in `wright list` and are automatically replaced when a real package is installed via `wright install`.
- Add `wright unassume <name>` to remove an assumed package record.
- Add `wright list --assumed` (`-a`) to filter the package list to assumed packages only.
- Compile-stage serialization: when multiple isolations run in parallel, compile stages are now serialized behind a semaphore so only one isolation compiles at a time with access to all CPU cores. Non-compile stages (configure, package, etc.) remain fully parallel. This eliminates the "long-tail effect" where light packages finish quickly and leave cores idle while heavy compiles continue with a fraction of available cores.

### Fixes
- Isolation `pivot_root` now falls back to `chroot` when running inside a chroot environment (e.g. LFS-style builds) where `pivot_root(2)` returns `EINVAL` due to the current root not being a real mount point.
- Lifecycle stage log messages now include the package name (e.g. `python: running stage: compile`) so concurrent isolation output can be attributed to the correct package.
- Remove dead code: unused `compress_zstd`, `decompress_zstd`, and `sha256_bytes` functions.

## [1.2.6] - 2026-02-22

### Features
- Add `wbuild run --skip-check` to skip only the lifecycle `check` stage while still running a full build pipeline (including fetch/verify/extract), without requiring `--stage` partial-build mode.

### Fixes
- Config files declared in `[backup]` now create `<path>.wnew` only when the live file already exists during upgrade. If the config path does not exist yet, the new file is installed directly to `<path>`.
- Isolation CPU budgets are now partitioned fairly across each launch wave, avoiding misleading same-wave allocations like `16`, `8`, `5` that summed above the host CPU count.

## [1.2.5] - 2026-02-22

### Changes
- CPU scheduling default now uses all available CPUs when `[build].max_cpus` is unset (instead of implicitly reserving 4 cores for the OS). The isolation status line no longer prints the "reserved 4 for OS" note.

### Features
- Add git fetch progress logging for `git+` sources: long fetches now emit transfer milestones (10% increments) so builds do not appear stalled during remote object downloads.

## [1.2.4] - 2026-02-22

### Features
- Layered config merging: all `wright.toml` files that exist (system `/etc/wright/`, user XDG, project-local `./`) are now merged in ascending priority order. Higher-priority files only need to set the keys they want to override; remaining keys are inherited from the layer below. The `--config` flag continues to bypass layering and load a single file as-is.
- Config file protection on upgrade: files declared in `[backup]` are never overwritten during an upgrade. The new package default is always written alongside as `<path>.wnew` with a warning so the user can diff and merge at their own pace. Files not declared in `[backup]` are overwritten directly as before.

### Fixes
- Fix `update_hashes` crash when a `git+` URI is listed in sources: the URI was passed directly to reqwest (which doesn't understand the `git+` scheme) instead of being skipped with `SKIP`.
- Fix git source cache directory name collision: repos sharing the same last URL path segment (e.g. `org-a/mylib.git` and `org-b/mylib.git`) now get distinct cache directories via a `<stem>-<8char-url-hash>` naming scheme.

## [1.2.3] - 2026-02-22

### Features
- FHS validation after the `package` stage: every file and symlink in `$PKG_DIR` is checked against the distribution's merged-usr path whitelist before the part is created. Violations produce a `ValidationError` with a clear hint (e.g. "install to /usr/bin"). Absolute symlink targets are also validated. Set `[options] skip_fhs_check = true` to bypass for edge cases such as kernel modules.

## [1.2.2] - 2026-02-21

### Changes
- Remove `optional` field from lifecycle stages. Stages either run and must pass, or are skipped via `--stage`. Use `--stage` to omit the `check` stage instead of silently ignoring test failures.

## [1.2.1] - 2026-02-21

### Changes
- Replace `--until` and `--only` lifecycle flags with a unified `--stage` flag that accepts multiple values (e.g. `--stage check --stage package`). Empty `--stage` runs the full pipeline; one or more `--stage` values run exactly those stages in pipeline order, skipping fetch/verify/extract (requires a previous full build).
- `wbuild fetch` now correctly stops after source extraction without running lifecycle stages.

## [1.2.0] - 2026-02-21

### Features
- Rename "sandbox" isolation environment to "isolation" throughout codebase, config, TOML fields, and docs
- Rename "worker" concurrency concept to "isolation" for consistency (`workers` → `isolations`, `nproc_per_worker` → `nproc_per_isolation`)
- Add `max_cpus` config field to hard-cap total CPU cores used; defaults to `available_cpus - 4` (minimum 1) to reserve headroom for the OS
- Print resource info at build start: active isolation count, total/available CPUs, and per-isolation CPU share
- Update all documentation for new terminology and CPU allocation model

## [1.1.2] - 2026-02-21

### Fixes
- Fix test call to `Builder::build` missing `force` and `nproc_per_worker` arguments introduced in 1.1.1

## [1.1.1] - 2026-02-21

### Fixes
- Add `.max(1)` guard to NPROC resolution for all build types (defensive; scheduler share was always ≥ 1 in practice)
- Add per-plan `jobs` cap in `plan.toml [options]` applied after `build_type` modifier and global cap
- Fix cli-reference.md output table: multi-worker with explicit `--verbose` correctly documented as echoed (may interleave), not captured
- Rewrite resource-allocation.md: three-layer model, semantic alias clarification for `make`/`rust`/`custom` build types, `[options.env]` substitution behaviour, NPROC resolution as explicit computation steps

## [1.1.0] - 2026-02-21

### Features
- Replace numeric `jobs` field in `plan.toml` with semantic `build_type` label (`default`, `make`, `rust`, `go`, `heavy`, `serial`, `custom`)
- Add `[options.env]` for injecting package-wide environment variables into all lifecycle stages
- Scheduler now dynamically derives `$NPROC` per active worker (`total_cpus / active_workers`) so compiler concurrency self-adjusts as the dependency graph fans out or collapses
- `build_type = "go"` auto-injects `GOFLAGS` and `GOMAXPROCS`; `build_type = "heavy"` halves the thread share to cap RAM pressure; `build_type = "serial"` forces single-threaded builds

## [1.0.2] - 2026-02-20

### Fixes
- Fix `ETXTBSY` error when installing or rolling back a package that replaces a running executable

## [1.0.1] - 2026-02-20

### Fixes
- Add `-c` short alias for `--clean` flag in `wbuild run`
- Fix spurious WARN on part root entry during package creation
- Track `Cargo.lock` for reproducible builds (removed from `.gitignore`)

## [1.0.0] - 2026-02-20

### Features
- Declarative TOML-based package plans with configure / compile / package lifecycle stages
- Sandboxed builds using Linux namespaces (mount, PID, network isolation)
- Split-package support for producing multiple output packages from a single build
- Bootstrap mode for building the initial system toolchain
- Git source support alongside HTTP part downloads
- Dependency resolution with build / runtime / link classification
- `replaces` and `conflicts` fields for package compatibility management
- `doctor` subcommand for system health diagnostics
- Stage-level exec (`wbuild run <pkg> --stage <stage>`) for targeted rebuilds
- Resource limits on build processes to prevent runaway builds
- SHA-256 checksum verification for downloaded sources
- part support: `.tar.gz`, `.tar.xz`, `.tar.bz2`, `.tar.zst`, `.zip`
- Symlink-aware tar packaging (parts symlinks as symlinks, not followed)
- Special file handling in parts (FIFO, char/block devices)
- Progress indicators for downloads and package operations
- Structured logging with `RUST_LOG` / `--log-level` control
- SQLite-backed package database

### Fixes
- Resolved empty root-entry warning during tar part creation
- Fixed unsafe part path detection (empty path vs. path traversal)
- Fixed URI name substitution for packages with version-templated URLs
- Fixed duplicate/conflicting file handling across split packages
- Mitigated potential resource exhaustion in allocation paths
- Correct `BUILD_DIR` remapping inside sandboxed environments
