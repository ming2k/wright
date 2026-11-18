---
id: ADR-0064
title: "System closure: rooted target state, boot contracts, and image output"
status: accepted
date: 2026-11-18
scope: [core/actions, core/resolve, cli, part/formats]
superseded_by: null
negative_knowledge: true
---

# 0064. System closure: rooted target state, boot contracts, and image output

- Status: Accepted
- Date: 2026-11-18
- Deciders: Core Engineering Team

---

## Context and Problem Statement

[ADR-0015](0015-folio-manifest-replaces-pack.md) made `wright launch` a
source-first bootstrap: a folio names plans, launch builds them into a target
root, and the target receives its own plans, folios, database, and
`wright.toml`. That model describes a **userspace closure** correctly, but it
does not describe a **bootable system**:

- resolution opened `config.general.db_path`, which `launch` did not rebase.
  A host database that already knew a plan name could cause launch to skip the
  plan in an empty target, then report success;
- `wright launch --dry-run` still ran crash recovery through the CLI context,
  creating a target database and a migration backup;
- folio hooks ran on the host under `sh`, without a target context, without a
  timeout, and without convergence: a bootloader or `/etc/fstab` hook was
  replayed on every launch;
- `[[provide]]` recorded a dependency assertion, but nothing verified that a
  provided kernel, initramfs, or bootloader existed in the target;
- `doctor` had no boot check, and `/boot` was excluded from audit by design;
- a folio was not a closed-world manifest: re-launching with a smaller folio
  left removed plans deployed;
- there was no system-level artifact. `launch` produced a mutable directory
  whose build state (`parts`, `store`, `sources`, workshop, ledger) lived
  inside the system root, and no manifest identified what the system contained.

The practical consequence is that "launch succeeded" and "the target boots"
were unrelated statements. A rescue USB or live image built this way depended
on an operator's handwritten hook being correct and idempotent.

At the same time, [ADR-0023](0023-parts-as-maintenance-ledger.md) deliberately
rejects distribution: no repositories, signing keys, or binary cache. An
image builder must not quietly reintroduce that model.

## Decision Drivers

- **Fail closed on bootability.** A declared boot contract that is not
  satisfied is a launch failure, not a warning.
- **One target, one registry.** Resolution, deployment, hooks, audit, and
  image packaging must read the same rooted state.
- **Dry runs have no side effects.** Previewing must not create or migrate a
  database.
- **Mechanisms over exhortations.** Mount points, hook idempotency, boot
  artifacts, and folio closure are enforced, not documented as user
  responsibilities.
- **Separate provisioning from packaging.** `launch` owns a root filesystem;
  `image` owns an artifact format. Neither owns the other's policy.
- **Preserve ADR-0023.** Images are local maintenance and recovery artifacts,
  not distribution products.

## Considered Options

- **Option 1: Extend `launch` into a complete image builder** (`--iso`), with
  bootloader and ISO logic in the same operation.
- **Option 2: Keep launch userspace-only, document the boot handoff, and add
  no boot contract or image artifact.**
- **Option 3: Make system closure explicit — rooted target state, a `[boot]`
  contract, target-context finalize hooks, closed-world launch, a system
  manifest, and a separate `wright image` operation.**
- **Option 4: Revive the ADR-0014 pack format for a single binary system
  artifact.**

## Decision Outcome

Chosen option: **Option 3**.

### 1. Rooted target state is a first-class configuration mode

`GlobalConfig` gains two derivations:

- `rooted_for_target(root)` rebases plans, folios, executors, caches, logs,
  ledger, forge workspace, and the registry under `root`. Query, audit, and
  doctor use this view of a self-contained target.
- `rooted_for_launch(root)` rebases artifacts, the forge workspace, logs, the
  ledger, and the registry, but keeps plan, folio, and executor sources on the
  host so launch can build the target from host recipes.

`resolve_build_set` takes an explicit database path. It opens an existing
database read-only and uses an empty in-memory registry when the path is
absent. Resolution never creates or migrates state.

### 2. Dry runs never recover or create state

The CLI runs crash recovery only for mutating commands that are not dry runs.
A dry run resolves against read-only state and returns before the target
skeleton is created. This applies to `launch`, `install`, `upgrade`, `remove`,
and `merge`.

### 3. Target preparation is validated

`launch` requires `--root` to be a mount point by default. Image staging and
tests pass `--allow-directory`. A non-empty directory is accepted only when it
already carries a Wright marker (`etc/wright/wright.toml` or
`var/lib/wright/wright.db`); otherwise `--allow-nonempty` is required. A
configurable free-space floor is checked before any work starts.

### 4. A folio may declare a boot contract

```toml
[boot]
kernel = "/boot/vmlinuz"
initramfs = ["/boot/initramfs.img"]
bootloader = "/boot/efi"
required_paths = ["/etc/fstab"]
cmdline = "quiet"
```

`launch` persists the contract as `/etc/wright/boot.toml`, verifies every
declared path after hooks, and fails when a kernel or initramfs is missing,
empty, or the wrong type. `doctor` verifies the contract on every target that
has one. `/boot` joins the audit scope only for targets that declared a boot
contract; declared boot paths are treated as known state, not drift.
`[[provide]]` remains a dependency assertion and never claims to provision
files.

### 5. Hooks have stages, target context, timeouts, and completion markers

- `post-launch` runs on the host with `$ROOT`/`$WRIGHT_ROOT`, for host-side
  orchestration.
- `finalize` runs inside the target root in a private mount namespace with
  `/dev`, `/proc`, and `/sys` bound, then `chroot`s. It is the supported place
  for `grub-install`, `dracut`/`mkinitcpio`, `fstab` generation, and ESP
  population. It requires root.
- Every hook has a timeout (default 600 seconds).
- Successful hooks are recorded against the hook script and the installed plan
  set. A converged rerun skips them; `--force` reruns them. `once = false`
  opts out for hooks that must run every time.

Plan-level transaction hooks remain transaction-time hooks for a live system.
They are not silently repurposed as bootstrap hooks.

### 6. A folio can be enforced as a closed world

`launch --exact` computes the dependency closure from plan sources and fails
if the target contains deployed plans outside it. `launch --prune` removes
those extras through the normal transactional removal path before the
exactness check. Images use this mode.

### 7. Launch writes a system manifest; image packaging is a separate command

`launch` writes `var/lib/wright/system.toml`: the resolved plan set with
registry provenance, provided externals, boot contract, architecture, wright
version, and build timestamp.

`wright image --root <staged-root> --output <file> --format squashfs|iso`
builds the artifact from that manifest. It:

- excludes build state (`parts`, `store`, `sources`, ledger, hook markers,
  workshop, logs) unless `--keep-build-state` is given;
- requires a complete boot contract for ISO output;
- uses `mksquashfs` and `grub-mkrescue` as explicit host tools;
- writes a SHA-256 image manifest next to the output.

The image is a **local recovery artifact**. It is not a repository, a signed
distribution, or a binary cache. Sharing the folio remains the supported way
to reproduce a system on another machine.

## Positive Consequences

- A successful launch with a boot contract now means the declared boot
  artifacts exist. "Unbootable but reported success" is no longer a normal
  outcome.
- Target-root commands cannot silently read the host registry or host parts.
- Dry runs are safe for CI, image builders, and operators.
- Bootloader and initramfs work has a supported execution context instead of
  a host-shell convention.
- A rescue image has an auditable system manifest and a content hash.
- The folio can be used as an exact system definition, not only as a
  convergent package list.

## Negative Consequences

- **Breaking:** a `--root` directory that is not a mount point now needs
  `--allow-directory`; a non-empty non-Wright directory needs
  `--allow-nonempty`.
- **Breaking:** hooks run once per script and system identity by default;
  `--force` is required to replay them. `once = false` is the explicit
  opt-out.
- **Breaking:** a declared `[boot]` contract that is unmet fails launch.
- **Breaking:** resolution against a missing database no longer creates one.
- Image output depends on host tools (`mksquashfs`, and `grub-mkrescue` for
  ISO). These are deliberately not bundled into the wright binary.
- A finalize hook requires root and a target `/bin/sh`; rootless image staging
  cannot execute target-context hooks.
- `/boot` audit is conditional, so a target without a boot contract still
  treats `/boot` as host-owned.

## Rejected Alternatives & Negative Knowledge

### Why `launch --iso` was rejected

ISO assembly needs host tools, a bootloader layout, and a GRUB/EFI policy.
Putting it in `launch` would make every bootstrap depend on image tooling and
would couple a root filesystem to one artifact format. The operation boundary
also matters: a root can be repaired, inspected, and re-imaged without
rebuilding it.

### Why the ADR-0014 pack format was not revived

The pack format bundled pre-built archives, an overlay tree, and a manifest.
It was superseded because it duplicated package state and did not solve host
isolation. A system manifest is descriptive, not a binary bundle; the image
builder consumes the live root and its registry rather than a second archive
format.

### Why `[[provide]]` was not made a boot proof

`provide` describes an external dependency: a VPS kernel outside the target
root, a host toolchain, or a container runtime. It has no filesystem
footprint by design. Overloading it with target-local file requirements would
make the two meanings indistinguishable. Boot artifacts are target-local and
belong in `[boot]`.

### Why `/boot` is not always audited

On a host that owns its kernel, `/boot` is high-churn and outside Wright's
claim. Auditing it unconditionally would drown `doctor --drift` in false
positives. A target that declares a boot contract is making the opposite
claim, so the audit scope follows the contract.

### Why hook idempotency is not left to documentation

A bootloader or `fstab` hook that appends on every launch is a correctness
bug that only appears on the second run. A completion marker keyed by script
and system identity makes convergence a mechanism; `once = false` keeps
the escape hatch explicit.

## Related

- [ADR-0015](0015-folio-manifest-replaces-pack.md) — source-first launch
- [ADR-0023](0023-parts-as-maintenance-ledger.md) — parts are ledger entries,
  not distribution products
- [ADR-0044](0044-command-privilege-classes-and-read-only-query-path.md) —
  read-only query path
- [Launch design](../explanation/launch-design.md)
- [Distribution model](../explanation/distribution-model.md)
