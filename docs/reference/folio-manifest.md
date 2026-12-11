# Folio Manifest (`<name>.toml`)

Reference for the folio manifest format consumed by `wright launch` and
`wright install`.

A folio is a declarative list of plans that form a coherent system (a
minimal base, a development workstation, a container image, …).  It
contains no pre-built artefacts — only plan names, external assumptions,
optional post-launch/finalize hooks, and an optional boot contract.

Unknown keys and tables are rejected at parse time.

## File Location

Folio files are bare TOML files named after the folio: `core.toml`,
`desktop.toml`, etc.  They live in the `folios/` directory of a plan
repository, next to its plans
([ADR-0067](../adr/0067-folios-live-in-plan-repositories.md)):

```
/var/lib/wright/repo/
├── repo.toml
├── plans/        ← plan recipes (per-part)
│   ├── gl/glibc/plan.toml
│   └── ba/bash/plan.toml
└── folios/       ← system recipes (per-system)
    ├── core.toml
    └── desktop.toml
```

`@name` resolves to `<root>/folios/<name>.toml` in the first plan root that
has it: `wright launch --plans <DIR>` (if given), then `plans_dir`, then each
`extra_plans_dirs` entry in order. A folio name follows the plan-name rule
(`[a-z0-9][a-z0-9._+-]*`), and the file must declare that name in
`[folio].name`. `folios/` holds nothing but folio files; `wright lint` rejects
anything else, and checks that every listed plan exists.

## `[folio]` (required)

| Field         | Type            | Required | Default | Description                                  |
|---------------|-----------------|----------|---------|----------------------------------------------|
| `name`        | string          | yes      | —       | Folio identifier; used in `@name` references |
| `version`     | string          | yes      | —       | Free-form version label                      |
| `description` | string          | no       | `""`    | Human-readable summary                       |
| `plans`       | list of strings | no       | `[]`    | Plan names to forge and deploy               |

`version` is not compared or resolved.  Bump it when the folio's plan list
or configuration changes.

```toml
[folio]
name        = "core"
version     = "1.0"
description = "Minimal usable system"
plans       = ["glibc", "bash", "coreutils", "openssl"]
```

## `[[provide]]` (optional, repeatable)

Parts the target system is expected to provide but which Wright did not
deploy.  Common examples: the kernel on a VPS, the host toolchain during
LFS bootstrap, a pre-installed bootloader.

Each entry is recorded in the target database via `wright db provide` before
any plans are built, so dependency checks pass.

| Field     | Type   | Required | Description                          |
|-----------|--------|----------|--------------------------------------|
| `name`    | string | yes      | Part name to assume as provided      |
| `version` | string | yes      | Version string for the provided part |

```toml
[[provide]]
name    = "linux"
version = "6.12.0"
```

## `[[hook]]` (optional, repeatable)

Shell scripts executed after all plans are built and deployed.

| Field     | Type    | Required | Description |
|-----------|---------|----------|-------------|
| `stage`   | enum    | yes      | `"post-launch"` (host) or `"finalize"` (target chroot); unknown values are errors |
| `script`  | string  | yes      | Shell command to execute |
| `timeout` | integer | no       | Wall-clock limit in seconds; defaults to 600 |
| `once`    | bool    | no       | Skip a completed hook on a converged rerun; defaults to `true`. Set `false` to run every launch |

`post-launch` hooks run on the host under `sh -c`; both `$WRIGHT_ROOT` and
`$ROOT` are set to the target root path. They are **not** sandboxed.

`finalize` hooks run inside the target after all plans are deployed, in a
private mount namespace with `/dev`, `/proc`, and `/sys` bound, then `chroot`.
They require root and are the supported place for bootloader installation,
initramfs generation, and `fstab` writing. Plan-level transaction hooks do not
run during launch.

```toml
[[hook]]
stage  = "post-launch"
script = """
echo "myhost" > $ROOT/etc/hostname
ln -sf ../usr/share/zoneinfo/UTC $ROOT/etc/localtime
echo "LANG=en_US.UTF-8" > $ROOT/etc/locale.conf
ln -s /etc/sv/sshd $ROOT/var/service/sshd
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

## `[boot]` (optional)

Boot contract for a target that must boot on its own. Paths are absolute
inside the target.

| Field            | Type     | Required | Description |
|------------------|----------|----------|-------------|
| `kernel`         | string   | no       | Kernel path; must be a non-empty regular file |
| `initramfs`      | array    | no       | Initramfs paths; each must be a non-empty regular file |
| `bootloader`     | string   | no       | Bootloader file or directory path |
| `required_paths` | array    | no       | Additional files or directories that must exist |
| `cmdline`        | string   | no       | Kernel command line used by `wright image --format iso` |

A declared contract that is not satisfied fails launch. Launch stores the
contract at `/etc/wright/boot.toml`; `doctor` verifies it and, for targets
with a contract, includes `/boot` in the audit scope. Declared paths and
declared directories are treated as known state; declare a directory such as
`/boot/grub` when a tool generates files beneath it.

```toml
[boot]
kernel = "/boot/vmlinuz"
initramfs = ["/boot/initramfs.img"]
bootloader = "/boot/efi"
required_paths = ["/etc/fstab"]
cmdline = "quiet root=live:CDLABEL=WRIGHT_LIVE"
```

## Full Example

```toml
[folio]
name        = "container-base"
version     = "2026.05"
description = "Minimal container image"
plans = [
    "glibc",
    "bash",
    "coreutils",
    "sed",
    "gawk",
    "grep",
    "tar",
    "gzip",
    "openssl",
]

[[provide]]
name    = "linux"
version = "6.12.0"

[[hook]]
stage  = "post-launch"
script = "echo container > $ROOT/etc/hostname"
```

## Related

- [How to write a folio](../how-to/write-a-folio.md)
- [Launch design](../explanation/launch-design.md)
