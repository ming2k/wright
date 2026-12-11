# First Steps with Wright

This tutorial walks you through the core Wright workflows after you have completed the [Getting Started](../tutorials/getting-started.md) guide.

## Overview

Wright is source-first:

- `wright build` manufactures staging directories from plans (pass `--seal` to create `.wright.tar.zst` archives).
- `wright install` resolves, builds, seals, and deploys plans onto the live system (or deploys pre-built archives directly with `--no-build` or `.wright.tar.zst` paths).

## Build and Seal Your First Part

```bash
wright build --seal hello
```

This builds the `hello` plan into a staging directory, slices `staging/` into `outputs/` according to `[[output]]` rules (if any), and seals `.wright.tar.zst` archives into `parts_dir`.

## Resolve and Build

`wright build` builds the targets and their build/link dependencies. To build a specific dependency subset from a query:

```bash
wright info hello --deps --match=outdated | wright build
```

## Lint a Plan

Validate a plan's syntax and dependency graph statically before building:

```bash
wright lint hello
```

## Update Checksums

Automatically compute and update SHA-256 checksums in `plan.toml`:

```bash
wright build zlib --checksum
```

## Apply Plans to the Live System

`wright install` is the primary source-first command. It resolves targets, pulls in missing dependencies, builds what is needed, and deploys cleanly:

```bash
wright install hello
wright install zlib openssl
wright install ./plans/bash
wright install hello --dry-run
```

## Deploy Pre-Built Archives and Upgrade

```bash
wright install --no-build hello
wright upgrade hello
wright upgrade all
```

## Remove and Inspect

```bash
wright remove nginx
wright remove --cascade nginx
wright list --filter orphan
wright info nginx --tree --rdeps
wright list --long
wright info nginx --files
wright doctor nginx
wright doctor
```

## Clean Up Old Archives

`wright clean --stale` keeps only the latest archive of each part and removes
the superseded ones. Preview the removal set with `-n` first:

```bash
wright clean --stale -n
wright clean --stale
```

## Typical Workflows

### Separated Build and Deploy

```bash
wright build --seal hello
sudo wright install --no-build hello
```

### Source-First Maintenance

```bash
wright install hello openssl
wright upgrade all
```

### Explicit Rebuild Scope

```bash
wright info openssl --rdeps=all --rdeps-depth=0 | wright build --force --seal
wright upgrade openssl
```

## Next Steps

- Learn how to [write a plan](../how-to/write-a-plan.md)
- Browse the [how-to guides](../how-to/index.md)
- Read the [explanations](../explanation/index.md)
