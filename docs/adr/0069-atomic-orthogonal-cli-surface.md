---
id: ADR-0069
title: "Atomic orthogonal 12-command CLI surface and strict privilege separation"
status: accepted
date: 2026-12-11
scope: [cli, core/actions]
superseded_by: null
negative_knowledge: true
---

# 0069. Atomic orthogonal 12-command CLI surface and strict privilege separation

- Status: Accepted (refines [ADR-0032](0032-cli-surface-consistency.md), [ADR-0043](0043-registry-as-derived-index-and-maintenance-surface.md), and [ADR-0044](0044-command-privilege-classes-and-read-only-query-path.md))
- Date: 2026-12-11
- Deciders: Core Engineering Team

---

## Context and Problem Statement

Wright's CLI grew to 21 top-level subcommands with significant overlap, privilege-class leaks, and low-frequency bloat:

1. **Privilege-class violations ([ADR-0044](0044-command-privilege-classes-and-read-only-query-path.md)).**
   - `doctor` lived in the Read/Query group yet embedded System mutations (`--repair`, `--restore`, `--snapshot`) behind an `is_mutating()` dispatch hack.
   - `lint` was documented as a static plan checker yet embedded `--verify`, which opened the live registry database and SHA-256-verified deployed files (hardcoding `/`, ignoring `--root`).
   - `launch` mutates a target rootfs and registry yet lived in the `Build & Packaging` group.
2. **Redundant single-purpose commands.**
   - `check` was a strict subset of `doctor`, delegating to the exact same `health::run_standard_checks`.
   - `files`, `owner`, `plan`, and `history` were four thin single-facet wrappers with no unified `info` command.
   - `package` (`seal`) duplicated `build --seal`.
   - `merge` duplicated direct archive deployment (`install` already deploys cached parts and `.wright.tar.zst` inputs are syntactically unambiguous) and clashed with [ADR-0068](0068-compact-ledger-and-live-deck-cli.md)'s `deploy` terminology.
   - `storage` only ran `du` on Wright's workspace directories and pointed operators at `clean` flags, while `clean -n` already reports exact reclaimable byte totals.
   - `graph --web` embedded an entire `hyper` HTTP server and web frontend inside the core package manager binary solely for browser graph visualization, while `resolve` and `graph` overlapped on read-only dependency queries.
3. **Flag drift and collisions ([ADR-0032](0032-cli-surface-consistency.md)).**
   - `--root` was duplicated across 13 subcommand structs instead of being a global option.
   - `list -f` (`--filter`) collided with global `-f` (`--force`).
   - `--deep` meant `--deps-depth` on `install`/`upgrade`/`resolve`, but ELF `DT_NEEDED` scanning on `check`.
   - `build --fresh` still carried a legacy `--clean` alias already removed elsewhere, and `lint --recursive` was accepted and silently ignored.

## Decision

Consolidate the CLI from **21** top-level commands into **12** atomic, orthogonal commands strictly partitioned by [ADR-0044](0044-command-privilege-classes-and-read-only-query-path.md) privilege classes, with zero legacy compatibility shims:

### 1. System Management (`System` class — 5 commands)

Every command in this class mutates a target rootfs and/or `wright.db`. Non-dry-run invocations take the exclusive command lock and run crash recovery (for `launch`, after target validation).

| Command | Single Responsibility | Absorbed / Changes |
| :--- | :--- | :--- |
| `install` | Install targets onto the system (`plan`, `@folio`, `.wright.tar.zst` archives, or `--no-build` prebuilt parts from inventory) | Absorbs `merge` (auto-detects `.wright.tar.zst`, adds `--no-build` and `--nodeps`); drops `--deep`/`--upgrade-deps` aliases |
| `upgrade` | Upgrade installed targets with reverse ABI rebuilds (`--rdeps` / `--no-rdeps`) | Drops `--deep`/`--upgrade-deps` aliases |
| `remove` | Remove deployed parts (`--recursive`, `--cascade`, `--force`, `-n`, `-y`) | Uses global `--root` |
| `launch` | Bootstrap / converge a target rootfs with boot contract and finalize hooks ([ADR-0064](0064-system-closure-boot-contract-and-image-output.md)) | Reclassified from `Build` to `System`; requires global `--root` |
| `db` | Registry lifecycle administration: `repair`, `snapshot`, `restore`, `provide` | Extracts mutating registry ops out of `doctor` and top-level `provide` |

### 2. Build & Local Workspace (`Local` class — 3 commands)

Every command in this class operates exclusively on local build workspaces, caches, or image files, and never mutates the live rootfs or `wright.db`.

| Command | Single Responsibility | Absorbed / Changes |
| :--- | :--- | :--- |
| `build` | Compile/stage plans locally and optionally seal archives (`--seal`, `--fetch`, `--checksum`, `--stage`, `--until-stage`) | Absorbs `package` (`seal`); drops legacy `--clean` alias on `--fresh` |
| `image` | Package a launched staging root into squashfs or live ISO ([ADR-0064](0064-system-closure-boot-contract-and-image-output.md)) | Requires global `--root` |
| `clean` | Reclaim disk space across workspaces, archives, CAS store, sources, ledger, and logs (`--all`, `-n`) | Adds `--all`; `storage` removed |

### 3. Inspect & Diagnostics (`Read` class — 4 commands)

Every command in this class is 100% read-only, opens the database strictly via `open_read_only`, acquires no write locks, and never runs crash recovery.

| Command | Single Responsibility | Absorbed / Changes |
| :--- | :--- | :--- |
| `list` | List deployed plans and parts (`-l`, `--plan-only`, `--part-only`, `--filter`, `--json`) | Drops `-f` short flag collision on `--filter` |
| `info` | Unified read-only inspector: target overview, `--files`, `--plan`, `--history` (target or global), `--deps`/`--rdeps`/`--tree`, and path ownership (`--owner` or auto-detected filesystem path) | Absorbs `files`, `owner`, `plan`, `history`, `resolve`, and `graph` (embedded `hyper` web server removed) |
| `doctor` | Pure read-only system health verification (integrity, files, deps, `--deep` ELF, `--verify` SHA-256, `--integrity-only`, `--drift`, `--json`) | Absorbs `check` and `lint --verify`; deletes `is_mutating()`, `--repair`, `--restore`, `--snapshot`, `--audit` |
| `lint` | Pure static `plan.toml` repository validation (zero DB access) | Drops `--verify` and dead `--recursive` flag |

### 4. Global Options & Flag Uniqueness

- `--root <DIR>` is promoted to a true global `Cli` option, removing 13 per-command declarations. Commands that require an explicit target root (`launch`, `image`) validate its presence directly.
- `-f` is globally unique for `--force`.
- `--deep` is globally unique for ELF `DT_NEEDED` scanning on `doctor`. Forward dependency depth uses `--deps-depth` everywhere without hidden aliases.

### 5. Removed Components (Negative Knowledge)

- **Embedded HTTP server (`graph --web`):** Removed along with `hyper`, `hyper-util`, `http-body-util`, and `bytes`. A system package manager must not ship a web server and frontend assets in its core binary.
- **`storage`:** Removed. Measuring reclaimable caches is handled by `wright clean --all -n`; general disk accounting is the job of standard Unix tools (`du`, `df`), and per-package deployed footprint belongs in `wright info`.
- **`merge`, `package`/`seal`, `check`, `files`, `owner`, `plan`, `history`, `provide`, `resolve`, `graph`:** Removed as top-level commands with no compatibility aliases.

## Consequences

- **Positive:** 43% reduction in top-level commands (21 → 12); zero mixed-privilege commands; `doctor` is strictly read-only; four HTTP server crates dropped from workspace dependencies; global `--root` and short-flag contracts hold uniformly across the entire CLI.
- **Negative:** Breaking CLI change for scripts invoking removed subcommands (`merge`, `package`, `files`, `owner`, `plan`, `history`, `check`, `provide`, `resolve`, `graph`, `storage`) or `doctor --repair/--restore/--snapshot`, `lint --verify`, `list -f`, `--deep` (as `--deps-depth`).
