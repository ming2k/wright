---
id: ADR-0065
title: "Strict Command Boundary Between install and upgrade, and Explicit Reverse-Dependency Opt-Out"
status: accepted
date: 2026-11-18
scope: [cli, core/engine]
superseded_by: null
negative_knowledge: true
---

# 0065. Strict Command Boundary Between install and upgrade, and Explicit Reverse-Dependency Opt-Out

- Status: Accepted
- Date: 2026-11-18
- Deciders: Core Engineering Team
- Consulted: Architecture Group
- Informed: Maintainers

---

## Context and Problem Statement

Before this decision, `wright install` and `wright upgrade` had an asymmetric and confusingly overlapping contract:

1. **`install` silently performed unguarded upgrades**:
   `wright install` defaulted target matching to `MatchPolicy::Outdated` while leaving reverse-dependency expansion (`--rdeps`) off by default. Running `wright install <pkg>` on an already-installed, outdated package quietly upgraded `<pkg>` without rebuilding its `link_deps` consumers—creating silent ABI skew—while also carrying `--rdeps`, `--rdeps-depth`, `--no-inhibit-rebuild`, and `--match` flags that belonged to upgrade/maintenance workflows.
2. **`upgrade` lacked an explicit reverse-dependency opt-out**:
   `wright upgrade` already rejected uninstalled targets (`use 'wright install <target>' to deploy it)`), yet hardcoded `rdeps: DepDomain::LINK`. When an operator intentionally wanted to upgrade only specific packages (e.g., `wright upgrade optics tessera`) and accept that unready downstream consumers (`sigil`, `arca`, `typio`) are not rebuilt yet, `upgrade` offered no way to suppress reverse expansion—forcing operators to misuse `wright install` as a backdoor.

## Decision Drivers

- **Symmetric Command Boundaries**: `install` owns deploying uninstalled plans; `upgrade` owns updating already-installed plans. Neither command silently crosses into the other's domain.
- **Safe Defaults, Explicit Escape Hatches**: `upgrade` continues to protect ABI consistency by default (`rdeps: DepDomain::LINK`), while offering an explicit, unmistakable `--no-rdeps` flag when the operator accepts downstream ABI risk.
- **Zero Legacy Drag**: Remove upgrade-oriented flags (`--rdeps`, `--rdeps-depth`, `--no-inhibit-rebuild`, `--match`) from `wright install` rather than keeping deprecated shims.

## Considered Options

- **Option 1: Strict `install` / `upgrade` Boundary + `--no-rdeps` and `--rdeps` on `upgrade` (Chosen)**
  - `wright install` defaults to `MatchPolicy::Missing`, rejects already-installed outdated targets with an error directing the operator to `wright upgrade`, and removes `--rdeps`, `--rdeps-depth`, `--no-inhibit-rebuild`, and `--match` from its CLI surface.
  - `wright upgrade` gains `--no-rdeps` (disabling reverse-dependency expansion; conflicts with `--rdeps`, `--rdeps-depth`, and `--no-inhibit-rebuild`) and `-r, --rdeps [<DOMAIN>]` (defaulting to `link` when omitted), consolidating all reverse-dependency rebuild workflows under `upgrade`.
- **Option 2: Keep `install` as a dual-purpose "converge" command and only add `--no-rdeps` to `upgrade`**
  - Discarded: leaves `wright install <outdated-pkg>` silently bypassing ABI protection and keeps redundant reverse-dependency flags on `install`.
- **Option 3: Overload `--rdeps-depth=0` to mean "disable rdeps"**
  - Discarded: `0` already means unlimited depth in [ADR-0047](0047-bidirectional-subgraph-expansion-and-blast-radius-control.md) (`--rdeps-depth=0`); overloading it would break existing scripts and violate depth semantics.

## Decision Outcome

Chosen option: **Option 1: Strict `install` / `upgrade` Boundary + `--no-rdeps` and `--rdeps` on `upgrade`**.

### Architectural Changes

1. **`wright install` Contract**:
   - `InstallArgs` exposes only installation-scoped options (`--deps`, `--deps-depth`, `--force`, `--fresh`, `--no-cache`, `--dry-run`, `--yes`, `--root`).
   - `InstallRequest` adds `reject_outdated_targets: bool` (enabled by `wright install`, disabled for internal callers `execute_upgrade` and `execute_launch`).
   - Before resolution, `install` checks expanded targets against `InstalledDb` (read-only). Any target that is already installed and outdated fails validation with an actionable error pointing to `wright upgrade <targets>`. Up-to-date installed targets remain idempotent no-ops (or rebuild under `--force`).
2. **`wright upgrade` Contract**:
   - `UpgradeArgs` adds `--no-rdeps` (`conflicts_with_all = ["rdeps", "rdeps_depth", "no_inhibit_rebuild"]`) and `-r, --rdeps [<DOMAIN>]` (defaults to `link`).
   - `execute_upgrade` accepts `rdeps: DepDomain` instead of hardcoding `DepDomain::LINK`.

### Positive Consequences

- **Clear Mental Model**: `install` is for missing plans; `upgrade` is for installed plans. Both reject out-of-domain targets symmetrically.
- **Intentional Partial Upgrades**: Operators can run `wright upgrade optics tessera --no-rdeps` directly instead of abusing `wright install`.
- **Cleaner CLI Surface**: `wright install --help` no longer advertises reverse-dependency or match-policy knobs.

### Negative Consequences

- **Breaking CLI Change**: Scripts invoking `wright install <pkg> --rdeps=...` or `wright install <pkg> --match=...` must migrate to `wright upgrade <pkg> --force --rdeps=...` or `wright resolve ...`.
- **Operator Responsibility with `--no-rdeps`**: Skipping reverse-dependency rebuilds during `upgrade --no-rdeps` can leave un-rebuilt consumers broken if the upgraded library breaks ABI; this is intentional and explicit.

---

## Rejected Alternatives & Negative Knowledge

### Why Keeping `install` as a Dual-Purpose Command (Option 2) Was Discarded

Allowing `install` to silently upgrade outdated packages while `rdeps` defaulted to empty created a silent footgun: the command that looked most basic (`wright install`) was the one that bypassed ABI safety, while the command meant for updates (`wright upgrade`) lacked an explicit opt-out.

### Why Overloading `--rdeps-depth=0` (Option 3) Was Discarded

In [ADR-0047](0047-bidirectional-subgraph-expansion-and-blast-radius-control.md), `--rdeps-depth=0` explicitly means unbounded traversal (`usize::MAX`). Repurposing `0` to mean "disabled" would invert the meaning of existing commands and conflate traversal depth with domain selection.
