# Terminology

Wright uses the Ship of Theseus metaphor: the ship keeps sailing while its parts are replaced.

## Core Terms

| Term | Definition |
|------|------------|
| **Plan** | A `plan.toml` build definition. Describes how to fetch, build, and produce one or more parts. |
| **Part** | A built `.wright.tar.zst` archive. The installable unit. |
| **System** | The live machine under management, tracked in `wright.db`. |
| **Inventory** | The local stock of built part archives in `parts_dir`, scanned on demand — there is no separate catalogue database. Used for reuse, rollback, and audit. See [Local Part Inventory](local-inventory.md). |
| **Output** | A named sub-part produced by a single plan. A plan can declare multiple outputs (e.g. `gcc` and `libstdc++` from one build). |
| **Target identifier** | The universal plan/output grammar accepted by commands that act on deployed state: `plan` or `plan:*` addresses every deployed output of a plan, `output` or `plan:output` addresses one output. A bare name that is also one of its plan's outputs resolves to the plan; a bare name shared with a different plan's output is rejected with the absolute forms to use. See [ADR-0034](../adr/0034-plan-output-namespaces-and-part-layout.md) and [ADR-0063](../adr/0063-bare-name-containment-resolution.md). |
| **Folio** | A `<name>.toml` manifest in a plan repository's `folios/` naming the plans that form a coherent system, plus `[[provide]]` external assumptions, `[[hook]]` post-launch/finalize scripts, and an optional `[boot]` contract. Referenced as `@name` by `wright launch` and `wright install`. See [Folio Manifest](folio-manifest.md). |
| **Assembly** | An informal grouping of plans (a directory of plan directories) processed together by `wright install` or `wright build`. |
| **Pack** | A removed `.wright.pack.tar` artifact that bundled a `pack.toml` manifest, the part archives it referenced, and an optional `overlay/` configuration tree. The format and the `wright pack` command were removed; the **folio** manifest takes its place. See [ADR-0015](../adr/0015-folio-manifest-replaces-pack.md). |
| **Launch** | The act of converging a target root from a folio manifest or from plan names, performed by `wright launch`. The target gets its own `wright.db`, plan tree, executors, and `wright.toml`. It is self-contained in package state; the `wright` executable is present only if a plan or hook installs it. |
| **Boot contract** | The optional `[boot]` section of a folio, persisted as `<root>/etc/wright/boot.toml`. Declares the kernel, initramfs, bootloader, and required paths that launch must verify before reporting success. |
| **Finalize hook** | A `[[hook]]` with `stage = "finalize"` that runs inside the target after deployment. Used for bootloader installation, initramfs generation, and fstab writing. |
| **System manifest** | `<root>/var/lib/wright/system.toml`, written by launch. Records the resolved plan set with provenance, provided externals, boot contract, architecture, and wright version. Consumed by `wright image`. |
| **Image** | A squashfs or hybrid BIOS/UEFI ISO built by `wright image` from a launched root. A local recovery artifact with a SHA-256 manifest, not a distribution channel. |
| **Overlay** | An optional `/-rooted` tree that used to ship inside a pack for base config like `/etc/hostname` and `/etc/fstab`. In the folio era, post-install config is handled by folio `[[hook]]` post-launch or finalize scripts instead. |

## Dependency Terms

| Term | Definition |
|------|------------|
| **`build_deps`** | Tools and headers needed during compilation. Mounted into the isolation environment at build time only. Not persisted in the installed registry. |
| **`link_deps`** | ABI-sensitive shared libraries linked by the built binary. Trigger reverse rebuilds when they change. Not persisted in the installed registry. |
| **`runtime_deps`** | Parts required for this part to function after installation. Declared per-output. Recorded in the installed registry as advisory facts; missing targets are surfaced by `wright doctor` but do not block install. |
| **`replaces`** | Names of parts this part supersedes. Used by `wright install`/`wright upgrade` to migrate references after a rename or split. |
| **`conflicts`** | Names of parts that cannot coexist with this part. Hard install-time constraint; install is rejected unless `--force`. |

## Dependency States

Each registered part is independently characterized by these three states.
A part can be `registered` without being `satisfied`, and `satisfied`
without being `runnable`. See
[Dependency DAG](../explanation/dependency-dag.md).

| State | Meaning |
|-------|---------|
| **registered** | The part exists in `wright.db` and its files are on disk. |
| **satisfied** | Every entry in the part's `runtime_deps` resolves to another registered part (directly or via `replaces`). |
| **runnable** | The part actually executes — every dynamic-loader request, dlopen target, and data file is present. |

## Origin Values

The `origin` field on an installed part records how it entered the system.

| Origin | Meaning |
|--------|---------|
| `dependency` | Pulled in automatically to satisfy another part's dependency. Eligible for orphan cleanup via `wright remove --cascade`. |
| `build` | Installed as part of a build wave by `wright install`. |
| `manual` | Explicitly requested by the user. Never auto-removable. |
| `external` | Declared as provided by the host system via `wright db provide`. Has no filesystem footprint; used to satisfy dependency checks during bootstrap. |

Origins follow a promotion hierarchy: `dependency < build < manual`. Wright
automatically promotes an origin when you explicitly install a part that was
previously pulled in at a lower tier.  `external` is managed exclusively via
`wright db provide` / `wright remove`.

## Execution Metaphor

Wright uses a three-tier conceptual metaphor to describe the journey of source
code into a running system.  Each tier corresponds to a different scale of
abstraction.  See [Execution Hierarchy](../explanation/execution-hierarchy.md)
for a full discussion.

| Abstract Tier | Term | Contains | Metaphor |
|---------------|------|----------|----------|
| Macro | **Delivery** | resolve → build → seal → deploy | The grand journey of an artifact from source code to a live, installed part. |
| Micro | **Foundry** | charge → forge → mold | The workshop inside the build step where raw materials are transformed into shaped artifacts. |
| Atomic | **Stage** | e.g. `compile` | A single workstation on that line — one script, one purpose. |

- A **Delivery** is the complete lifecycle of a plan.  A plan is first **resolved**
  (targets discovered from the plan index, converted to canonical `plan.toml` paths),
  then **built**
  (sources fetched by Charge, forged by Forge, and cast into outputs by Mold),
  then **sealed**
  (FHS-validated, ELF-linted, packed into a `.wright.tar.zst` archive), and
  finally **deployed** (extracted onto the target root, recorded in `wright.db`).
  Deployments use a temporary **WAL** (Write-Ahead Log) for crash recovery and a
  permanent **History** table for auditing.
  Commands like `wright install` orchestrate many deliveries in dependency-safe
  waves.

- A **Foundry** is the workshop where the build step of a delivery happens.
  It orchestrates three subsystems, each with its own stages:

  - **Charge** — source preparation stages: procuring raw materials (`fetch`),
    assaying purity (`verify`), and breaking them down (`extract`).
  - **Forge** — build execution stages: the core transformative process where
    source is heated, hammered, and shaped (`prepare`, `configure`, `compile`,
    `check`, `staging`).  The forge engine uses OverlayFS layers and hash-chain
    checkpoints for incremental builds.
  - **Mold** — output slicing stage: pouring the forged artifact into molds to
    produce distinct, named **outputs** based on the plan's `[[output]]` rules.
    Mold is the **sole** owner of output division; Seal only consumes the result.

  Plans may declare a custom stage order via `pipeline_order` or
  per-MVP-phase ordering.

- A **Stage** is the smallest unit of work — a single script fragment declared
  in `plan.toml` under `[pipeline.<name>]`, or a built-in operation like
  `fetch`, `verify`, `extract`, or `slice`.  Each forge stage runs in an
  optional sandbox with pre- and post-hooks (`pre_<stage>`, `post_<stage>`).
  Stages support checkpoint-based resume: a completed stage is not re-run on
  retry unless `--force-stage` is used.

## Build Terms

| Term | Definition |
|------|------------|
| **MVP build** | A reduced first-pass **pipeline** run that excludes certain dependencies to break a cycle. Defined by `mvp.toml` alongside `plan.toml`. |
| **Full build** | The second pass after an MVP build; runs with all dependencies restored. |
| **Isolation** | A sandboxed environment for running forge stages. Levels: `none`, `relaxed`, `strict`. |
| **Sysroot** | A read-only copy of the host's `/usr`, `/bin`, and `/lib` trees used as the root for `strict`-isolation builds. |
| **Merged base** | The `base/` directory under a build root: a reflink/hard-link union of the extracted source and all completed stage layers, used to populate the next stage's `target/` working tree. Rebuilt from the surviving layers whenever `.base_manifest` disagrees with the checkpoints. See [ADR-0037](../adr/0037-real-directory-stage-trees.md). |
| **Source digest** | The content address of a plan's resolved sources: a hash over each source's own content (a `local` file's bytes, an `http` source's checksum, a `git` snapshot's pinned ref). The single source-derived input to every cache key — the charge marker, the build key, and the root of the forge stage hash chain. See [ADR-0054](../adr/0054-content-addressed-source-identity.md). |
| **Volatile plan** | A plan with a source whose content cannot be known before it is fetched (`git_metadata = true`, or an `http` `sha256 = "SKIP"` source not yet cached). A volatile plan is granted no reuse: charge always re-materializes, no checkpoint is honoured, and the CAS is neither read nor written. See [ADR-0054](../adr/0054-content-addressed-source-identity.md). |
| **Plan drift** | A deployed plan no longer matching the plan on disk — because `plan.toml` changed, or because a file the plan bundles (`[[sources]] type = "local"`) changed. Selection (`wright upgrade`) and reporting (`wright doctor`) both consider the whole plan, not just `plan.toml`. See [ADR-0055](../adr/0055-plan-drift-covers-bundled-sources.md). |
| **Cold build** | An explicit `--no-cache` invocation that transactionally purges the unverifiable source cache and the CAS, keeps verified pinned `http` inputs, re-fetches every unproven source, and denies every derived reuse for the selected build set. It never deletes `parts_dir` archives. See [ADR-0057](../adr/0057-transactional-cold-purge-and-trust-boundary.md). |

## Writing Guidance

- Say **plan** for build definitions, not "package", "formula", or "recipe".
- Say **part** for built archives, not "package" or "binary".
- Say **system** for the live machine being modified, not "host" or "target".
- Say **output** when referring to a specific named sub-part from a multi-output plan.
- Say **build** for the delivery step (the macro operation), **foundry** for the
  workshop that executes it, and **forge** for the build-execution subsystem
  inside the foundry.
