# Plan Build

This document follows a single **Delivery** — the complete journey of a plan
through resolve, build, seal, and deploy.

## Complete Flow

When a user runs `wright install zlib`, the plan goes through the following
stages. Each batch waits for the previous batch to finish resolving, building,
sealing, and deploying before it begins. This wave-by-wave approach ensures
that when `zlib`'s `configure` stage looks for OpenSSL headers, they are
already present in the system root.

```mermaid
flowchart TD
    subgraph Resolve["1. Resolve"]
        D["Walk plan directories\nfind plan.toml files"]
        D2["Build name → path index"]
        R["Resolve targets to\ncanonical plan.toml paths"]
        EP["Expand dependencies\nand topologically sort\ninto batches"]
    end

    subgraph Build["2. Build (per task, parallel within batch)"]
        subgraph Charge["Charge"]
            FF["fetch / verify / extract"]
        end
        subgraph Forge["Forge"]
            FP["prepare → configure → compile → check → staging"]
        end
        subgraph Mold["Mold"]
            FS["slice outputs"]
        end
    end

    subgraph Seal["3. Seal (batch-level, after all builds succeed)"]
        SV["FHS validation"]
        SL["ELF lint"]
        SC["create .wright.tar.zst"]
    end

    subgraph Deploy["4. Deploy (batch-level)"]
        IX["extract archive"]
        IC["conflict detection"]
        IF["copy files to root"]
        ID["update database"]
        IH["run hooks"]
    end

    D --> D2 --> R --> EP

    EP -->|"wave 0"| FF --> FP --> FS
    FS -->|seal| SV --> SL --> SC
    SC -->|deploy| IX --> IC --> IF --> ID --> IH

    EP -.->|"wave 1 (after wave 0 deployed)"| FF
    EP -.->|"wave N"| FF
```

## Recovery at Every Stage

The plan can be interrupted at any point, and the next identical command will continue from where it stopped:

- **Before resolve**: Resolution reads the registry and plan tree; it does not decide reuse from part archives.
- **During build**: `source/` reuse (charge marker), stage checkpoints, and the CAS skip already-completed work.
- **Before deploy**: If the part is already deployed and the sealed archive hash matches, deployment is skipped.
- **During deploy**: Database transactions ensure that a failed deploy leaves the system in its previous state.
- **To deny all of it**: `--no-cache` transactionally purges the unverifiable source cache and the CAS (verified pinned inputs are kept), then bypasses every reuse decision for the selected build set (ADR-0057).

This means a plan is never "half-deployed" in the database without its files, and never "half-built" on disk without its checkpoints. The boundaries are explicit and recoverable.

---

## 1. Resolve

Resolution is the first step of a delivery. It encompasses plan discovery, target resolution, dependency expansion, and execution plan construction. Once complete, Wright knows exactly which plans to build and in what order.

### Plan Discovery

A plan begins as a `plan.toml` file in one of the plan roots: the primary
`plans_dir` (default `/var/lib/wright/repo`), then each `extra_plans_dirs`
entry in configured order. When a command such as `wright install`,
`wright build`, or `wright package` runs, the first step is discovery.

`PlanIndex::discover` (`crates/wright-plan/src/discovery.rs`) opens each root
and reads its optional `repo.toml`
([ADR-0066](../adr/0066-scalable-plan-repository-architecture.md)):

- A `sharded-v1` root is never walked to find one plan. The plan named `zlib`
  can only be at `plans/zl/zlib/plan.toml`, so a lookup is a single `stat`.
- A `scan` root (the default) is walked once, reading only the `name` field of
  each `plan.toml`. Two files declaring the same name in one root are an error.

A name found in several roots resolves to the earliest root; the later copies
are shadowed. Full manifest parsing is deferred until a plan participates in
the command, and the complete catalog of every root is built only for bulk
operations such as `wright lint` and `wright graph`. A command that touches a
handful of plans in a repository of thousands pays for a handful.

### Target Resolution

The user provides targets — plan names, directory paths, or folio references such as `@core`. `resolve_targets` (`src/planning/resolver.rs`) consults the `PlanIndex` to convert these strings into canonical `plan.toml` paths.

- A bare name like `zlib` is looked up in the index.
- A path like `./plans/zlib` is resolved directly.
- A folio reference like `@core` is expanded later by `folio::expand_folio_references`.

If a target cannot be resolved, the command fails before any work begins.

### Dependency Expansion

Once the explicit targets are known, the system asks: "what else needs to be built?" This is the job of `resolve_build_set` (`src/planning/mod.rs`).

The function:

1. Starts with the explicitly requested plans.
2. Optionally expands missing dependencies (controlled by `--deps` and `--match` flags).
3. Optionally expands reverse dependents (controlled by `--rdeps`).
4. Filters out plans that do not match the selected policies (e.g. `--match=outdated` skips already-deployed plans).

The result is a flat list of plan names that constitute the **build set** — every plan that must be processed for this command to succeed.

### Execution Plan Construction

The build set is not executed in arbitrary order. `create_execution_plan` (`src/planning/mod.rs`) constructs a dependency graph and topologically sorts it into **batches**.

`build_dep_map` (`src/planning/graph.rs`) reads each plan's `build_deps` and `link_deps` to build a directed graph. Cycles are detected here. If a cycle exists, the system identifies MVP (Minimum Viable Product) candidates — plans that can be built with some dependencies temporarily excluded to break the cycle. This produces bootstrap passes such as `gcc:bootstrap` followed by a full `gcc` build.

The batches are ordered so that every plan in batch *n* depends only on plans in batches *0..n-1*. This guarantees that when a plan begins its delivery, all of its dependencies have already been resolved, built, sealed, and deployed.

Because all tasks in a batch are compiled against the same system state,
the batch is also **sealed and deployed as a unit**.  Deploying individual
tasks mid-batch would mutate the live system while sibling tasks were
still compiling, causing them to see an inconsistent dependency snapshot.

## 2. Build

Now the plan enters the foundry. `Foundry::build` (`src/foundry/mod.rs`) is responsible for turning the `plan.toml` description into populated `staging/` and `outputs/` directories.

The build step comprises three subsystems, executed in strict order:

### 2.1 Charge — Source Materialization

`Charge::prepare` decides whether the source tree in `source/` can be reused. It resolves each source to a **content address** and hashes the set into a `SourceDigest` (ADR-0054); the digest is compared against `.charge_prepared` in the build directory.

- If the digest matches, `.charge_prepared` exists, `source/` is still present, and no source is *volatile*, `fetch`/`verify`/`extract` are skipped entirely.
- Otherwise `source/` is wiped and sources are fetched from the source cache (`source_dir/`), verified against their SHA256 checksums, and extracted into `source/`.

The content address is the source's own bytes wherever that is knowable without doing the work: a `local` source is addressed by the SHA-256 of its file, an `http` source by its declared `sha256` (or, for `SKIP`, by the cached artefact once fetched). Editing a `local` file therefore changes the digest, and the marker written for its predecessor can never mask it.

A source whose content cannot be known before it is fetched — `git_metadata = true`, or an `http` `SKIP` source not yet in the cache — makes the plan **volatile**. A volatile plan short-circuits nothing: it always re-materializes, never honours a forge checkpoint, and neither consults nor populates the CAS. A plan whose inputs are not content-addressable gets no reuse.

The source cache is persistent across builds. A tarball is only downloaded again if it is missing or its checksum fails.

`--no-cache` is the explicit exception (ADR-0057). It transactionally stages and journals the purge of the shared source cache and CAS store, then refuses the marker as well, so every unverifiable source is fetched again and every stage is re-run. A written `sha256` is a proof, not a cache: a pinned `http` entry whose bytes still match is kept and reused; git named-ref snapshots and `SKIP` entries are always discarded. This is the only way to observe a named git ref that moved, since `url + ref` — and therefore the `SourceDigest` — does not change when the ref does. The deploy hash-skip is disabled too, and sealed archives in `parts_dir` are never deleted by the purge.

These three charge stages are **not** a batch-level preprocessing step. Each task in a batch runs its own `fetch` → `verify` → `extract` sequence inside the `tokio::spawn` that calls `Foundry::build`. A task that finishes extract proceeds directly into `configure`; it does **not** wait for sibling tasks to finish extracting.

### 2.2 Forge — Build Execution

With sources ready, the **Forge** runs. `Forge::run` (`src/foundry/forge/mod.rs`) executes the plan's forge stages in order: `prepare`, `configure`, `compile`, `check`, `staging`.

`Forge::run` begins at `prepare` because `Charge::prepare` has already handled the source stages (`fetch`, `verify`, `extract`). The forge therefore proceeds through the user-defined stages only.

Before each stage, the forge computes an input hash chained from the stage's script, environment variables, and the preceding stage's hash. The chain is *rooted* in the plan's `SourceDigest`, so any change to the resolved sources invalidates the first stage and cascades through all downstream stages. If `.wright-pipeline.json` records a matching hash with status `COMPLETED`, the stage is skipped. On success, the hash is committed. See [Checkpoint Recovery](checkpoint-recovery.md) for the full design.

Each stage runs inside an isolation sandbox (OverlayFS) with configurable resource limits. Pre- and post-hooks (`pre_<stage>`, `post_<stage>`) run around the main stage script.

### 2.3 Mold — Output Slicing

After the `staging` stage completes, `Foundry::build` calls `Mold::slice`. This hard-links files from `staging/` into `outputs/<name>/` directories according to the plan's `[[output]]` rules. A catch-all output with no `include` pattern keeps whatever remains. Any file not claimed by an output or a `[[discard]]` rule causes a fatal error.

**Mold is the sole owner of output division.** Seal never performs slicing; it only consumes the directories that Mold produces.

The result is a `FoundryResult` containing paths to the sliced output directories.

## 3. Seal

A populated `outputs/` directory tree is not the final product. `package_outputs` (`src/seal/execute.rs`) turns the sliced outputs into `.wright.tar.zst` archives.

For each output:

1. FHS validation checks that every file lives in an allowed path (`/usr/bin`, `/usr/lib`, `/etc`, etc.).
2. Optional ELF lint checks that dynamic dependencies declared in `runtime_deps` are satisfied.
3. `archive::create_part` packs the output directory into a compressed archive with an embedded `PARTINFO` metadata file.

The archive is written to `parts_dir/` (default `/var/lib/wright/parts`). Its filename includes the part name, version, release, and architecture: `zlib-1.3.1-1-x86_64.wright.tar.zst`.

Sealing always writes a fresh archive. `--force` only re-slices `outputs/` from `staging/`; it does not decide whether the archive is written. The previous archive remains the rollback copy until this write replaces it.

**Seal's responsibility is strictly packaging.** It does not slice outputs, decide which files belong where, or interpret `[[output]]` rules. Those concerns belong to **Mold**.

## 4. Deploy

The final step is moving the archive's contents onto the target system. `deploy_parts_with_explicit_targets` (`src/transaction/deploy.rs`) handles this.

### 4.1 Batch Validation

Before any files touch the filesystem, the deployer validates that all outputs belonging to the same plan share the same version and release. Mixed revisions within a single plan are rejected.

### 4.2 Extraction and Conflict Detection

The archive is extracted into a temporary directory. The deployer then:

1. Checks `replaces` — if the new part replaces a deployed part, the old part is removed.
2. Checks `conflicts` — if any conflicting part is deployed (and `--force` was not used), the deploy aborts.
3. Scans every file in the archive and checks whether any path is already owned by a different deployed part. These are recorded as **shadows** (diverted files).

### 4.3 Filesystem Transaction

A database transaction begins. Files are copied from the temporary extraction directory into the target root (`/` by default, or a chroot). If this step fails, the transaction is rolled back and any files already written are restored from backups.

### 4.4 Database Recording

After files are safely on disk, the deployer updates the `InstalledDb`:

- The plan is registered (or updated) in the `plans` table.
- The part is inserted into the `parts` table with its hash and origin (`Manual` or `Dependency`).
- Every file is recorded in the `files` table with its metadata.
- Shadowed files are recorded in the `shadowed_files` table.
- Runtime dependencies, conflicts, and replacements are recorded in their respective tables.

Only after the database transaction commits are the changes considered permanent.

### 4.5 Hooks

If the part defines deploy hooks (`pre_install`, `post_install`, `post_upgrade`), they run at the appropriate moments:

- `pre_install` runs before files are copied.
- `post_install` runs after the database transaction commits.

Hook failures are logged as warnings but do not abort the deploy.
