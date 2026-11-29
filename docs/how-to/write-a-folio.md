# How to Write a Folio

A **folio** is a declarative manifest naming the plans that form a
coherent system.  `wright launch` reads a folio, resolves and builds every
plan it names, deploys the outputs into a target root, and verifies an
optional boot contract.

For the full field list see [the reference](../reference/folio-manifest.md).

## Where Folios Live

Folios are bare TOML files in the `folios/` directory of a plan repository,
next to the plans they name:

```
/var/lib/wright/repo/
├── repo.toml
├── plans/                    # plan recipes
│   ├── gl/glibc/plan.toml
│   ├── ba/bash/plan.toml
│   └── ng/nginx/plan.toml
└── folios/                   # system recipes
    ├── core.toml
    ├── desktop.toml
    └── container.toml
```

Plan recipes describe how to build a single part; folios describe how to
combine many parts into a system. They live in the same repository so they
are versioned, linted, and mirrored together.

When you reference a folio with `@core`, Wright uses the first
`<root>/folios/core.toml` among the plan roots: `wright launch --plans <DIR>`
(if given), then `plans_dir`, then `extra_plans_dirs` in order. The file must
declare `name = "core"`. Run `wright lint` to check that every plan a folio
lists exists.

## Minimal Folio

A folio requires only a name and a version.  Everything else is optional.

```toml
[folio]
name    = "core"
version = "1"
plans   = ["glibc", "bash", "coreutils"]
```

Every entry in `plans` must correspond to a plan directory under a plans
search dir.

## External Assumptions

Use `[[provide]]` to mark parts the target system already provides.
Wright records each entry in the target database before building any
plans, so dependency checks succeed without Wright attempting to deploy
those parts. `provide` is a dependency assertion, not a file-provisioning
mechanism: it never copies a kernel, bootloader, or library into the target.
For bootable systems, declare the real files in `[boot]`.

```toml
[[provide]]
name    = "linux"
version = "6.12.0"

[[provide]]
name    = "busybox"
version = "1.36"
```

Typical use cases:

- The **kernel** on a VPS or container where it lives outside the target root.
- A **host-provided toolchain** during LFS-style bootstrapping.
- A **bootloader owned by the host** rather than the target.

These are dependency assertions. A kernel or bootloader that must exist
*inside* a bootable target belongs in `[boot]`, not `[[provide]]`.

## Hooks

Use `[[hook]]` to run shell commands after every plan has been built and
deployed. Two stages are supported:

| Stage | Runs | Context |
|-------|------|---------|
| `post-launch` | On the host after deployment | `sh -c`; `$ROOT` and `$WRIGHT_ROOT` point at the target |
| `finalize` | Inside the target after all plans | chroot with `/dev`, `/proc`, `/sys` bound; requires root |

`finalize` is the supported stage for bootloader installation, initramfs
generation, and `fstab` writing. Plan-level transaction hooks remain
transaction-time hooks for a live system and do not run during launch.

Hooks have a timeout (default 600 seconds) and run once per hook script plus
system identity. A converged rerun skips a completed hook; `--force`
replays it, and `once = false` opts out for hooks that must run every launch.

```toml
[[hook]]
stage  = "post-launch"
script = """
echo "wright" > $ROOT/etc/hostname
ln -sf ../usr/share/zoneinfo/UTC $ROOT/etc/localtime
echo "LANG=en_US.UTF-8" > $ROOT/etc/locale.conf
for svc in sshd ntpd; do
    ln -sf /etc/sv/$svc $ROOT/var/service/$svc
done
"""

[[hook]]
stage   = "finalize"
timeout = 900
script  = """
grub-install --target=x86_64-efi --efi-directory=/boot/efi --boot-directory=/boot --removable
dracut --force
grub-mkconfig -o /boot/grub/grub.cfg
"""
```

This keeps Wright init-system-agnostic — whether your target uses runit,
systemd, or OpenRC, the folio author controls the finalization behaviour.

## Boot Contract

A bootable target should declare `[boot]`. Paths are absolute inside the
target. Launch verifies them after hooks and writes
`/etc/wright/boot.toml` for later `wright doctor` checks.

```toml
[boot]
kernel = "/boot/vmlinuz"
initramfs = ["/boot/initramfs.img"]
bootloader = "/boot/efi"
required_paths = ["/etc/fstab", "/boot/grub/grub.cfg"]
cmdline = "quiet root=live:CDLABEL=WRIGHT_LIVE"
```

`kernel` and every `initramfs` entry must be non-empty regular files.
`bootloader` and `required_paths` may be files or directories. A declared
contract that is not satisfied fails launch; declaring no contract leaves the
target as a userspace-only system.

## Testing a Folio

Test against a disposable target root before applying to the live system:

```bash
# A test directory is not a mount point; production targets should be mounted.
wright launch --root /mnt/test --allow-directory --folio ./folios/core.toml
wright launch --root /mnt/test --allow-directory --plans ./repo @core
wright launch --root /mnt/test --allow-directory @core vim curl
```

`--dry-run` prints the deploy plan without touching the target root or
the database:

```bash
wright launch --root /mnt/test --allow-directory --plans ./plans @core --dry-run
```

## Composing Folios

A repository's `folios/` directory typically holds several manifests, each
describing a different system profile:

```
folios/
├── base.toml         # glibc, bash, coreutils — absolute minimum
├── core.toml         # base + openssl, curl, vim — usable shell
├── maintenance.toml  # make, gcc, binutils — build toolchain
├── desktop.toml      # wayland, pipewire, firefox — graphical
└── container.toml    # core minus container-inappropriate parts
```

Multiple folios can be layered into one target root in a single command:

```bash
wright launch --root /mnt/new --plans ./repo @base @core @desktop
```

Their `plans`, `[[provide]]`, and `[[hook]]` blocks are merged in order.

## Self-Contained Targets

`wright launch` mirrors every plan source dir and every referenced folio
file into the target under `/var/lib/wright/`, and writes a fresh
`/etc/wright/wright.toml` that points at the target-local paths.  The
deployed system can therefore run `wright install`, `wright upgrade`, or
`wright launch` against itself with no reference to the host tree.

Re-running launch against the same root converges drift: unchanged plans
are skipped, changed plans are rebuilt, missing plans are added, and the
synced sources are refreshed.

## Full Desktop Example

```toml
[folio]
name        = "desktop"
version     = "1"
description = "Wayland-based desktop system"

plans = [
    # Core
    "glibc", "bash", "coreutils", "util-linux",
    "e2fsprogs", "eudev", "kmod", "procps-ng",
    # Networking
    "openssl", "curl", "wget",
    # Graphics
    "mesa", "libdrm", "libinput", "libxkbcommon",
    # Wayland
    "wayland", "wayland-protocols", "wlroots",
    # Desktop
    "sway", "foot", "firefox",
    # Fonts
    "fontconfig", "freetype", "noto-fonts",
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
for svc in sshd dbus elogind; do
    ln -sf /etc/sv/$svc $ROOT/var/service/$svc
done
"""
```
