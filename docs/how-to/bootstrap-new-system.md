# How to Bootstrap a New System

`wright launch` fills an empty mount point with a complete, self-contained
Wright system.  This guide covers the end-to-end process: preparing the target,
choosing a launch strategy, executing the bootstrap, and verifying the result.

For the design rationale, see [Launch Design](../explanation/launch-design.md).

## Prerequisites

Before launching, prepare the target root yourself: partition the disk, format
it, and mount it (e.g. at `/mnt/new`).  `wright launch` does not partition
disks — it fills a mounted root. By default `--root` must be a mount point; use
`--allow-directory` only for image staging or tests. A non-empty directory that
is not already a Wright target requires `--allow-nonempty`; a fresh ext4
`lost+found` directory is ignored.

If the target is hosted on infrastructure that supplies a kernel and bootloader
(VPS, container image), declare those as `[[provide]]` entries in your folio so
dependency checks pass without Wright trying to install them.

The host must have a working toolchain matching the target's architecture.
If the target uses a different libc or architecture, build a seed system on a
matching host first.

## Choose a Launch Strategy

| Strategy | Command | When to use |
|----------|---------|-------------|
| **Folio file** | `wright launch --root <root> --folio <file>` | The folio fully describes the system. One command, one artifact. |
| **Folio reference** | `wright launch --root <root> --plans <repo> @<name>` | Folios come from each plan repository's `folios/`. Composable: `@base @desktop`. |
| **Plan names** | `wright launch --root <root> --plans <dir> <names...>` | Ad-hoc or experimental target. No folio needed. |

## Strategy 1: Launch from a Folio File

A folio file (`<name>.toml`) names every plan in the system, declares external
assumptions, and optionally runs post-launch hooks for system configuration.
Point `--folio` at it directly:

```bash
wright launch --root /mnt/new --folio ./core.toml
```

This is the simplest path: one file fully describes the target.

### Example folio for a minimal container

```toml
[folio]
name    = "container-base"
version = "2026.05"
plans   = ["glibc", "bash", "coreutils", "sed", "gawk", "grep", "tar", "gzip", "openssl"]

[[provide]]
name    = "linux"
version = "6.12.0"

[[hook]]
stage  = "post-launch"
script = "echo container > $ROOT/etc/hostname"
```

### Example folio for a bare-metal workstation

```toml
[folio]
name    = "desktop"
version = "1"
plans   = [
    "glibc", "bash", "coreutils", "util-linux",
    "e2fsprogs", "eudev", "kmod", "procps-ng",
    "openssl", "curl", "wget",
    "mesa", "libdrm", "libinput", "libxkbcommon",
    "wayland", "wayland-protocols", "wlroots",
    "sway", "foot", "firefox",
]

[[provide]]
name    = "linux"
version = "6.12.0"

[[hook]]
stage  = "post-launch"
script = """
echo "wright-desktop" > $ROOT/etc/hostname
ln -sf ../usr/share/zoneinfo/Asia/Shanghai $ROOT/etc/localtime
echo "LANG=en_US.UTF-8" > $ROOT/etc/locale.conf
for svc in sshd dbus; do
    ln -sf /etc/sv/$svc $ROOT/var/service/$svc
done
"""
```

Declaring `linux` as provided means the kernel lives outside the target root
(a VPS or container). A self-booting bare-metal target instead needs a kernel
plan, a `finalize` hook, and a `[boot]` contract; see
[How to write a folio](write-a-folio.md).

See [How to write a folio](write-a-folio.md) for the complete folio format.

## Strategy 2: Launch from Folio References

Keep folios in the `folios/` directory of a plan repository. Use `--plans` to
search another repository first, for both its plans and its folios.

```bash
# Launch the @core folio from a repository checkout
wright launch --root /mnt/new --plans ./repo @core

# Compose multiple folios
wright launch --root /mnt/new --plans ./repo @base @desktop

# Mix folios with explicit plan names
wright launch --root /mnt/new --plans ./repo @core vim curl
```

Without `--plans`, Wright uses the configured `plans_dir` and
`extra_plans_dirs`:

```bash
wright launch --root /mnt/new @core
```

### How folios are discovered

When you write `@core`, Wright searches:

1. `<DIR>/folios/core.toml` for the repository passed to `--plans`, when set
2. `<plans_dir>/folios/core.toml`
3. `<root>/folios/core.toml` for each `extra_plans_dirs` entry, in order

The first match wins.

## Strategy 3: Launch with Explicit Plan Names

For quick experiments or ad-hoc target roots, name the plans directly.
Wright resolves dependencies, computes forge waves, and deploys everything:

```bash
wright launch --root /mnt/new --plans ./plans bash coreutils glibc gcc
```

This path uses no folio — no assumptions, no post-install config.  It is
useful for testing a small set of plans in isolation before writing a folio.

## What Launch Does

Regardless of the strategy, `wright launch` runs the same sequence:

1. Refuses `/` as the target root and validates the target (mount point,
   non-empty policy, free space).
2. Creates the target directory skeleton (`var/lib/wright/`, `etc/wright/`,
   `var/log/wright/`).
3. Redirects the registry, `forge_dir`, `parts_dir`, source cache, logs, and
   ledger under the target root — no host pollution, and resolution reads the
   target registry, not the host's.
4. Copies plan directories, referenced folio manifests, and the executor
   directory into the target by comparing size, mtime, and content bytes;
   removes entries in the target that no longer exist on the host.
5. Writes `/etc/wright/wright.toml` inside the target, pointing all paths at
   target-local directories. The target can run wright itself only if a plan
   installs a binary built for its architecture and libc; a host glibc binary
   is not sufficient for a musl target.
6. Pre-registers `[[provide]]` entries from folios in the target database.
   `provide` is a dependency assertion; it does not copy files.
7. Drives the full `resolve → build → package → merge` pipeline wave by wave.
8. Runs `post-launch` hooks on the host and `finalize` hooks inside the target
   (hostname, locale, services, bootloader, initramfs, fstab).
9. With `--exact`/`--prune`, enforces the folio as a closed-world plan set.
10. Verifies the `[boot]` contract and writes `var/lib/wright/system.toml`.

After launch, the target has a fully populated `wright.db`.  Running
`wright list --root /mnt/new` shows every installed part with its origin.

## Dry-Run First

Before a full launch, verify what would happen:

```bash
wright launch --root /mnt/new --folio ./core.toml --dry-run
wright launch --root /mnt/new --plans ./plans @core --dry-run
```

The dry-run prints the deploy order, the plans that would be forged, and the
externals and hooks that would be applied — without writing any files.

## Re-Running Launch (Convergence)

`wright launch` is convergent.  If a previous run was interrupted or you
changed a plan on the host, re-run the same command:

```bash
wright launch --root /mnt/new --folio ./core.toml
```

- Plans already deployed and matching their source are **skipped**.
- Missing plans are **built and installed**.
- Changed plans are **rebuilt** (build → package → merge).
- Plan files in the target are **re-synced** if they differ from the host.
- Stale files in the target that no longer exist on the host are **removed**.

This means an interrupted launch (network failure, power loss, disk-full) is
recovered by re-running the same command.  The forger's stage-level
checkpointing means individual plans resume from their last completed stage.

## Forcing a Rebuild

To force every plan to rebuild and redeploy, even if already present:

```bash
wright launch --root /mnt/new --folio ./core.toml --force
```

## Verifying the Result

After launch completes, verify the target from the host:

```bash
# List every installed part
wright list --root /mnt/new --long

# Full health check
wright doctor --root /mnt/new

# File integrity check
wright doctor --files --root /mnt/new
```

All three should report clean immediately after a successful launch. Boot
contracts are verified by `doctor`; a target without one is treated as a
userspace-only system.

## Building a Rescue Image

Once a target root is launched and its boot contract is satisfied, package it
without rebuilding:

```bash
wright image --root /mnt/staging --format squashfs --output rescue.squashfs
wright image --root /mnt/staging --format iso --output rescue.iso
```

ISO output requires `mksquashfs` and `grub-mkrescue` on the host. Build state
(`parts`, `store`, `sources`, ledger, hook markers, workshop, logs) is excluded
unless `--keep-build-state` is passed. The image manifest is written next to
the output and records the system manifest plus the output SHA-256.

`wright image` packages the root; it does not synthesize a live initramfs. The
`[boot]` contract must point at a kernel and an initramfs that can mount the
squashfs (for example a dracut live image) and `cmdline` must describe how it
does so. The default command line is `root=live:CDLABEL=<label>`.

A plain live ISO has a read-only squashfs root. Rescue tools work, but wright's
registry, locks, and build state need a writable location; if you intend to
run wright from the live system, boot with a tmpfs/overlay or a persistent
partition. For a persistent rescue USB, launching directly onto the mounted
USB is simpler than a live image.

`wright image` does not sign the ISO or its kernel/GRUB. Secure Boot targets
need a signed shim/GRUB chain or Secure Boot disabled.

For a persistent rescue USB, prefer launching directly onto the mounted USB
and maintaining it with `wright upgrade`; see
[Launch Design](../explanation/launch-design.md#system-images).

## Inspecting the Target

The target is self-contained.  Examine it directly:

```bash
# The target has its own database
ls -lh /mnt/new/var/lib/wright/wright.db

# Plans were mirrored into the target as a sharded-v1 repository
ls /mnt/new/var/lib/wright/repo/plans/

# Folios were mirrored into the same repository
ls /mnt/new/var/lib/wright/repo/folios/

# The target's own wright.toml
cat /mnt/new/etc/wright/wright.toml
```

## Booting Into the Target

After launch and verification, the target is ready to boot.  The exact steps
depend on the environment:

**Bare metal / VM:**

Declare a `[boot]` contract in the folio and install the bootloader in a
`finalize` hook. Launch then fails unless the declared kernel, initramfs,
bootloader, and required paths exist:

```toml
[boot]
kernel = "/boot/vmlinuz"
initramfs = ["/boot/initramfs.img"]
bootloader = "/boot/efi"
required_paths = ["/etc/fstab"]

[[hook]]
stage = "finalize"
script = """
grub-install --target=x86_64-efi --efi-directory=/boot/efi --boot-directory=/boot --removable
dracut --force
grub-mkconfig -o /boot/grub/grub.cfg
"""
```

Then verify from the host:

```bash
wright doctor --root /mnt/new
```

`doctor` reports a boot-contract failure as an issue and audits `/boot` for
targets that declared one.

**Container (chroot):**

```bash
chroot /mnt/new /bin/bash
wright list       # runs inside the target, using the target's own database
wright doctor
```

**Container image (OCI):**

```bash
tar -C /mnt/new -c . | docker import - my-image:latest
```

## When to Use `wright db provide` Instead

`wright launch` is for filling a **fresh** target.  If Wright is being added to
an **existing** LFS-style system that you built by hand and you only need to
register what is already on disk, use `wright db provide` directly:

```bash
wright db provide --file /etc/wright/bootstrap.txt
```

See the [CLI reference](../reference/cli-reference.md#wright-db-subcommand).

## Replacing Provided Parts

If your folio declared `[[provide]]` entries (e.g. a host-supplied kernel) and
you later build a Wright-managed replacement, install it normally into the
target:

```bash
wright install --root /mnt/new linux
```

The provided record is replaced by a fully-managed part entry.

## Troubleshooting

**Launch refuses `/`:**
The target root must be a separate mount point.  Mount the target first:
`mount /dev/sda1 /mnt/new`.

**Build fails with "command not found":**
The host needs a working toolchain matching the target architecture.  If
cross-compiling, build a seed system on a matching host first.

**Dependency check fails on provided parts:**
Ensure every external part (kernel, bootloader, host toolchain) is listed in
`[[provide]]`.  Launch pre-registers them before any plan builds.

**Launch ran out of disk space:**
Free space on the target mount, then re-run the same command.  Completed waves
are not rebuilt; launch resumes where it stopped.

**Host `parts_dir` is polluted after launch:**
This should not happen — `forge_dir` and `parts_dir` are redirected under the
target root.  If it does, check that `--root` was passed and is not `/`.
