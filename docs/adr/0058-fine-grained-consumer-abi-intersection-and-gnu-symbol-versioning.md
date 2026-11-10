---
id: ADR-0058
title: "Fine-grained consumer ABI intersection and GNU symbol versioning"
status: accepted
date: 2026-11-10
scope: core/engine, wright-part, wright-actions
superseded_by: null
negative_knowledge: true
---

# 0058. Fine-grained consumer ABI intersection and GNU symbol versioning

- Status: Accepted
- Date: 2026-11-10
- Deciders: Core Engineering Team
- Consulted: Architecture Group
- Informed: Maintainers

---

## Context and Problem Statement

In [ADR-0045](0045-deterministic-abi-extraction-and-rebuild-inhibition.md), Wright introduced deterministic physical ABI extraction (`wright_part::abi`) and circuit-breaker rebuild inhibition. When a library updates, Wright inspects its ELF shared object (`.so`) exports and compares them against the pre-update deployed ABI.

While ADR-0045 dramatically reduced redundant builds, its evaluation model exhibited two fundamental limitations:

1. **Unversioned Symbol Identity**: ELF dynamic symbols were treated as bare string identifiers (`foo`). On modern Linux systems, GNU symbol versioning (`.gnu.version`, `.gnu.version_d`, `.gnu.version_r`) binds symbols to specific version nodes (e.g. `foo@@VER_2` vs compatibility alias `foo@VER_1`). Treating symbols without version fidelity produced false-positive compatibility assessments when version nodes bumped or false breaks when old versions were retained as hidden compatibility symbols.
2. **Coarse-Grained Part-Level Break Cascades**: When a library removed even a single legacy exported symbol (e.g. an obsolete internal helper), ADR-0045 flagged the entire library part as `Incompatible` (`SymbolsRemoved`). Consequently, **all** downstream reverse link dependents were forced to recompile, even if 99% of those consumers only imported standard, untouched APIs (e.g. `printf` or `deflate`) and never touched the removed symbol.

Wright requires an uncompromised, mathematically rigorous ABI verification model that guarantees binary runtime safety while eliminating false-positive rebuild cascades.

## Decision Drivers

- **Zero-False-Negative Binary Safety**: A package must never fail at runtime with a dynamic linker symbol lookup error.
- **Consumer-Specific Blast Containment**: An ABI change in library `A` must only trigger recompilation of downstream consumers that actually import the changed or removed symbols.
- **Full GNU Symbol Versioning Fidelity**: Model default exported versions (`@@`), non-default compatibility versions (`@`), and consumer version requirements (`DT_VERNEED`).
- **Zero Heavy External Dependencies**: Retain pure-Rust, in-memory parsing via `goblin` without shelling out to external tools (`nm`, `readelf`, or `libabigail`).

## Considered Options

- **Option 1: Fine-Grained Consumer Import Intersection with GNU Symbol Versioning (Chosen)**
  - Extract both exported symbols (with version nodes) and imported dynamic symbols (`SHN_UNDEF` cross-referenced with `DT_VERNEED`).
  - Store imported dynamic symbols in `PartAbi`.
  - When `SymbolsRemoved` occurs during an upgrade of `A`, calculate the set intersection between the removed symbols and each downstream consumer's imported symbols. If the intersection is empty, safely inhibit the rebuild of that specific consumer.
- **Option 2: Status Quo (ADR-0045 Coarse Part-Level Break Cascade)**
  - Treat any symbol removal in `A` as a universal break that forces all reverse dependents to rebuild. (Discarded: causes unnecessary mass rebuilds of unaffected tools).
- **Option 3: External DWARF/Libabigail Heavy Analysis**
  - Run full DWARF structural layout checking on every build. (Discarded: massive performance degradation, orders of magnitude slower than native ELF dynamic table parsing, requires large unstripped debuginfo).

## Decision Outcome

Chosen option: **Option 1: Fine-Grained Consumer Import Intersection with GNU Symbol Versioning**.

### Key Architectural Components

1. **GNU Symbol Versioning in `extract_elf_abi`**:
   - Parses `SHT_GNU_VERDEF` into a version index map (`vd_ndx -> version_name`).
   - Cross-references each exported dynamic symbol with `SHT_GNU_VERSYM`.
   - Default versions are canonically formatted as `name@@version`; non-default / hidden versions are formatted as `name@version`. Unversioned symbols remain `name`.

2. **Dynamic Imported Symbol Extraction (`extract_elf_imported_symbols`)**:
   - Scans undefined dynamic symbols (`SHN_UNDEF`) in both shared libraries and executables.
   - Cross-references `SHT_GNU_VERNEED` to capture version requirements (e.g. `name@version`).
   - Populates `imported_symbols: BTreeSet<String>` in `PartAbi`.

3. **Runtime-Equivalent ABI Diffing (`diff_abi`)**:
   - Distinguishes link-time defaults from runtime resolution: an existing binary requiring `name@version` can be satisfied at runtime by either `name@@version` or `name@version`.
   - Missing symbols are reported with exact version fidelity.

4. **Consumer-Specific Rebuild Inhibition (`symbols_intersect`)**:
   - When library `A` removes symbols (`SymbolsRemoved { missing }`):
     - For each direct downstream consumer `B`:
       - Query `B`'s recorded `imported_symbols`.
       - Run `symbols_intersect(missing, &b_imports)`.
       - If the intersection is empty: `B` is proven safe and **inhibited** from rebuilding.
       - If the intersection is non-empty: `B` imports the removed symbol and **cascades** into rebuild.
   - Universal breaks (`SonameChanged`, `LibraryRemoved`, `ExplicitEpochBump`, `PolicyInlined`) bypass consumer intersection and force all direct link dependents to rebuild.

### Positive Consequences

- **Extreme Build Storm Elimination**: Safely updates shared libraries with deprecations/removals without triggering mass rebuilds of consumers that do not touch those symbols.
- **Mathematical Binary Guarantee**: Zero risk of runtime dynamic linker lookup crashes.
- **Full Transitive Propagation**: Downstream consumers of an inhibited package are themselves transitively checked and inhibited.

### Negative Consequences

- Requires `PartAbi` to track imported dynamic symbols across deployed ELF binaries.

---

## Rejected Alternatives & Negative Knowledge

### Why DWARF Layout Checking (Option 3) Was Discarded

While DWARF analysis can detect internal C struct padding changes, running DWARF parsers on every build artifact adds prohibitive compute and memory overhead. Wright maintains zero-dependency ELF dynamic table parsing via `goblin`, relying on `abi_epoch` and `abi_stability = "inlined"` in plan manifests as the designated mechanism for struct memory layout changes.
