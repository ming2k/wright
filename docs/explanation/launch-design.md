# Launch Design

`wright launch` fills a target root with a coherent, origin-aware Wright system.
It exists as a peer to `wright install`, not a thin wrapper — it solves a
fundamentally different problem: bootstrapping a system from scratch into an
empty mount point.

## Mission

The mission of `wright launch` is **provisioning**: given a folio manifest (or a
set of plan names) and an empty target root, produce a self-contained,
self-maintaining Wright system inside that root.  The resulting system carries
its own database, its own copy of every plan and folio it was built from, and a
`wright.toml` that points at its own local directories — it needs nothing from
the host to continue operating.

## Why a Separate Command

`wright install` assumes a **live system**: the target root is `/`, the database
already exists, and Wright itself was probably installed by a prior Wright
invocation.  `wright launch` starts from nothing — no database, no directory
skeleton, no configuration, and a target root that may not even be bootable yet.

| Concern | `wright install` | `wright launch` |
|---------|------------------|-----------------|
| Target root | `/` by default | Must be explicit; refuses `/` |
| Database | Exists, shared | Created fresh inside target |
| Build outputs | Land on host | Redirected into target |
| Plan sources | Read from host | Copied into target for self-maintenance |
| External assumptions | Already registered | Registered from folio before build |
| Post-install config | Not applied | Applied by folio `[[hook]]` post-launch scripts |

The refusal to target `/` is deliberate.  Overwriting a running system's root
with a fresh bootstrap would corrupt the live system.  `launch` always operates
on a separate mount point.

## Operational Modes

`wright launch` has two operational modes, unified by the same core pipeline:

### Folio mode (`--folio`)

A single folio manifest (`<name>.toml`) drives the entire bootstrap.  The
folio names the plans, declares external assumptions, and optionally specifies
post-launch hooks.  This is the recommended path: one file fully describes the
target system.

```bash
wright launch --root /mnt/new --folio ./core.toml
```

### Target mode (`--plans` or positional targets)

Plan names and `@folio` references both resolve from the plan repositories:
`--plans <DIR>` first, then `plans_dir` and `extra_plans_dirs`. Folios come
from each repository's `folios/`
([ADR-0067](../adr/0067-folios-live-in-plan-repositories.md)). This is the
path for experimentation and ad-hoc target roots.

```bash
wright launch --root /mnt/new --plans ./repo bash coreutils glibc
wright launch --root /mnt/new --plans ./repo @core @desktop
wright launch --root /mnt/new @core # uses plans_dir and extra_plans_dirs
```

### What happens step by step

1. **Refuse `/`** — if the target root is `/`, abort immediately.

2. **Resolve** — load the folio (or expand `@folio` references against the
   folio search dirs), producing the merged plan list, the `[[provide]]`
   entries, the `[[hook]]` entries, and the set of folio files that need
   to be mirrored into the target.

3. **Dry run shortcut** — if `--dry-run` was passed, print the resolved
   plan list, provides, hook count, and boot contract, then exit without
   touching the target root or any database. Resolution itself is read-only:
   a missing target registry is treated as empty, never created.

4. **Validate the target** — require a mount point by default
   (`--allow-directory` for image staging), accept a non-empty directory only
   when it already carries a Wright marker (`--allow-nonempty` overrides), and
   check the free-space floor before any work starts.

5. **Skeleton** — create the target directory layout:
   `var/lib/wright/{parts,store,staging,lock,plans,folios,sources}`,
   `var/log/wright`, `var/tmp/wright`, `etc/wright/executors`.

6. **Redirect artefact paths** — derive a target-rooted configuration:
   `parts_dir`, `store_dir`, `source_dir`, `logs_dir`, `ledger_dir`,
   `forge_dir`, and `db_path` point inside the target. Plan, folio, and
   executor sources stay on the host; their contents are mirrored in the
   next step. Build outputs, sealed archives, source downloads, logs, and the
   registry all land in the target.

7. **Mirror plan, folio, and executor sources** — copy each plan directory,
   every referenced folio file, and the host executor directory into the
   target. Files are transferred only when they differ by size or mtime;
   entries in the target that no longer exist on the host are removed.

8. **Write target config** — generate `/etc/wright/wright.toml` inside
   the target, pointing every path at the target-local layout. A target can
   run `wright install`, `wright upgrade`, or `wright launch` against itself
   only if a plan (or a hook) also installs the `wright` executable; launch
   warns when `/usr/bin/wright` is absent.

9. **Pre-register assumptions** — insert each `[[provide]]` entry into
   the target's fresh `wright.db` so dependency checks pass. `provide` is a
   dependency assertion only: it never provisions files. Boot artifacts
   belong in `[boot]`, which is verified after deployment.

10. **Build → Package → Merge** — drive the full `resolve → build → package →
    merge` pipeline (`seal` is an alias of `package`), wave by wave, reusing
    `wright install`'s engine. Each completed wave is installed into the target
    before the next wave begins, so a plan's dependencies are already on disk
    when it enters its `configure` stage. **Plan-level deploy hooks
    (`pre_install`, `post_install`, etc.) are disabled during this phase**, as
    they are transaction-time hooks for a live system. Bootstrap system
    configuration belongs in folio hooks.

11. **Execute hooks** — run folio hooks in two stages. `post-launch` runs on
    the host under `sh -c` with `$WRIGHT_ROOT` and `$ROOT`; `finalize` runs
    inside the target in a private mount namespace with `/dev`, `/proc`, and
    `/sys` bound, then `chroot`s. `finalize` is the supported place for
    bootloader installation, initramfs generation, and `fstab` writing. Hooks
    have a timeout and a completion marker keyed by script and installed plan
    set; a converged rerun skips them unless `--force` or `once = false`.

12. **Enforce and verify** — with `--exact` or `--prune`, compare the deployed
    plans against the dependency closure of the folio (and remove extras for
    `--prune`). Verify the `[boot]` contract, then write
    `var/lib/wright/system.toml` describing the resolved plans, provenance,
    provides, boot contract, and wright version.

## Convergence

`wright launch` is **convergent**.  Re-running against the same target root does
not error or duplicate — it converges drift:

- Plans that are already deployed and match their source definition are skipped.
- Missing plans are built and installed.
- Changed plans are rebuilt (build → package → merge).
- Plan, folio, and executor files in the target are re-synced if they differ from the host.
- Assumed parts already registered are not duplicated.
- Completed hooks are skipped until the hook script or system identity changes.
- `--exact`/`--prune` can make the folio a closed-world definition.

This makes launch **re-runnable**.  An interrupted launch (network failure,
power loss, disk-full) is recovered by re-running the same command.  The
foundry's stage-level checkpointing means individual plans resume from their last
completed stage rather than restarting from scratch.

## Root Isolation

Every artefact produced by launch lives inside `--root`.  This has three
consequences:

1. **No host pollution.**  The host's `parts_dir`, `forge_dir`, and `wright.db`
   are never read for target decisions or written by launch. Running
   `wright launch --root /mnt/a @core` and `wright launch --root /mnt/b @desktop`
   in parallel cannot collide. Resolution uses the target registry read-only
   and falls back to an empty in-memory registry when it does not exist yet.

2. **The target is self-contained in package state.**  Its plan tree, folios,
   executors, part store, and database are local. It can run wright after boot
   only when a plan or hook installed `/usr/bin/wright`; launch warns when
   that binary is missing.

3. **Clean teardown.**  Removing the mount point removes every trace of the
   bootstrap.  No host-side databases or archives need manual cleanup.

## Relationship to the Ship of Theseus Metaphor

In Wright's metaphor, the live system is the ship that keeps sailing while
parts are replaced.  `wright launch` is the shipyard — it constructs a new ship
that can sail independently.  Once launched, the new system becomes a peer
ship, maintained through the same `install`, `upgrade`, and `remove` commands.

## Folio Manifest as the Source of Truth

The folio manifest (`<name>.toml`) is the single declarative file that
describes
everything needed to bootstrap a system.  It replaces the earlier pack format
(see [ADR-0015](../adr/0015-folio-manifest-replaces-pack.md)) which bundled
pre-built archives — a folio is a build recipe, not a binary bundle.  This means:

- The folio stays current as plans evolve; no separate archive-rebuild step.
- The same folio can produce a system for any architecture by rebuilding on a
  matching host.
- Folios compose: `wright launch --root /mnt/new @base @desktop` layers two
  manifests into one target root.
- A folio may declare a `[boot]` contract. Launch fails when the declared
  kernel, initramfs, bootloader, or required paths are absent.
- With `--exact` or `--prune`, the folio is also a closed-world package set,
  not only a convergent minimum.

## System Images

`wright image` is a separate operation. It consumes a launched root and its
`var/lib/wright/system.toml`, excludes build state, and produces either a
squashfs or a hybrid BIOS/UEFI ISO containing the squashfs, kernel, initramfs,
and GRUB menu. ISO output requires a complete `[boot]` contract. The image
manifest records the system manifest, output size, and SHA-256.

An image is a local recovery or inspection artifact. It is not a repository,
a signed distribution, or a binary cache; see
[ADR-0023](../adr/0023-parts-as-maintenance-ledger.md).

## When Not to Use Launch

- **Adding Wright to an existing system.**  If you already have a hand-built
  LFS system and only need to register what is on disk, use `wright db provide`.
  Launch expects an empty target root.

- **Installing or upgrading parts on a live system.**  Use `wright install` or
  `wright upgrade`.  Launch refuses to target `/` and creates or converges the
  target database.

- **Just building plans.**  Use `wright build`.  Launch is a full bootstrap
  pipeline, not a build tool.

## Related

- [ADR-0014](../adr/0014-launch-and-pack-format.md) — Original launch + pack design (superseded)
- [ADR-0015](../adr/0015-folio-manifest-replaces-pack.md) — Folio manifest replaces pack format
- [ADR-0064](../adr/0064-system-closure-boot-contract-and-image-output.md) — System closure, boot contracts, and image output
- [How to bootstrap a new system](../how-to/bootstrap-new-system.md)
- [How to write a folio](../how-to/write-a-folio.md)
- [Folio manifest reference](../reference/folio-manifest.md)
- [Execution hierarchy](execution-hierarchy.md) — Where launch fits in the three-tier metaphor
- [Architecture](architecture.md) — Overall system architecture
