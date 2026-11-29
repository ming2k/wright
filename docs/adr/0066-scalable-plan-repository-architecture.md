---
id: ADR-0066
title: "Scalable Plan Repository Architecture (Flat Identity, Sharded Layout, and Tier Policy)"
status: accepted
date: 2026-04-20
scope: [core/plan, core/resolve, cli]
superseded_by: null
negative_knowledge: true
---

# RFC / ADR-0066: Scalable Plan Repository Architecture

- Status: Accepted (implemented)
- Date: 2026-04-20
- Design Principles: **Occam's Razor** and **KISS** — minimum viable invariants that scale from 10 to 100,000+ plans with zero breaking migrations.

---

## 1. Purpose and Context

Wright plans are currently discovered by recursively walking every configured plan directory (`plans_dir` followed by `extra_plans_dirs`), sorting all `plan.toml` paths lexicographically, and inserting `name -> path` into a `HashMap` (`crates/wright-plan/src/discovery.rs`).

As plan repositories grow from tens to thousands of plans, four structural weaknesses appear:

1. **Silent duplicate overwrites**: two `plan.toml` files declaring the same `name` silently overwrite each other in `PlanIndex::discover`, and precedence between `plans_dir` and `extra_plans_dirs` is accidental (determined by lexicographical path sort).
2. **O(N) startup cost on point queries**: every `wright build <plan>` or `wright install <plan>` walks the entire plan tree and reads every `plan.toml` just to locate one plan.
3. **Directory sprawl and classification bikeshedding**: grouping plans into semantic directories (`net/`, `libs/`, `sys/`) creates perpetual placement debates, breaks paths when plans move, and still fails to bound directory size at scale.
4. **No declarative dependency-tier governance**: there is no mechanism to prevent core system plans from accidentally depending on experimental/testing plans.

At the same time, introducing mandatory namespaces into plan identity (e.g., `category/plan`) would create three-segment identifiers (`category/plan:output`), turn recategorization into breaking renames, and still fail to solve flat `/usr/bin` filesystem collisions (already governed by global deployed part uniqueness in [ADR-0034](0034-plan-output-namespaces-and-part-layout.md) and [ADR-0063](0063-bare-name-containment-resolution.md)).

---

## 2. Core Design Invariants (Four Orthogonal Dimensions)

Every design choice in this RFC follows one rule: **never couple unrelated dimensions**.

| Dimension | Mechanism | Mutability |
| :--- | :--- | :--- |
| **1. Logical Identity** | Flat global `plan` and `plan:output` names | Immutable once published |
| **2. Physical Storage** | Deterministic 2-char sharding (`plans/<shard>/<name>/plan.toml`) | Derived mechanically from `name` |
| **3. Governance & Semantics** | Optional `tier` / `tags` in `plan.toml` + `[tiers]` in `repo.toml` | Freely editable, zero migration cost |
| **4. Multi-Root Layering** | Existing ordered `plan_dirs` (`plans_dir`, then `extra_plans_dirs`) | Environment-local configuration |

---

## 3. Specification (In-Scope — Implement Exactly This)

### 3.1 Naming Contract (Flat Identity)

Plan names and output names MUST remain flat (no namespace prefixes).

- **Allowed character set**: ASCII lowercase regex `^[a-z0-9][a-z0-9._+-]*$`.
- **Forbidden characters**: `/`, `:`, `@`, whitespace, and uppercase letters.
  - `:` is reserved for `plan:output` / `plan:*` ([ADR-0034](0034-plan-output-namespaces-and-part-layout.md)).
  - `/` is reserved to prevent ambiguity with filesystem paths.
  - `@` is reserved for future optional repository pinning (`plan@repo`).
- **Validation location**: `crates/wright-plan/src/manifest/validate.rs` (enforce on `metadata.name` and every declared output name).
- **Intra-repo naming convention** (documentation/lint guidance, not a syntax change):
  - Ecosystem packages use prefixes (`python-*`, `perl-*`, `lua-*`, `font-*`).
  - Parallel major versions and variants use suffixes (`gtk3`, `gtk4`, `llvm18`, `linux-lts`, `*-bin`).
  - Rare unrelated upstream collisions use explicit semantic names (`nodejs`, `git-delta`, `helix-editor`) and `conflicts` when binary paths collide.

### 3.2 Optional Repository Descriptor (`repo.toml`)

Any plan root directory (`plans_dir` or an entry in `extra_plans_dirs`) MAY contain a `repo.toml` file at its root:

```toml
name = "official"
layout = "sharded-v1" # "sharded-v1" | "scan" (default: "scan")

[tiers]
# Maps each tier to the list of tiers its plans are allowed to depend on.
core    = ["core"]
extra   = ["core", "extra"]
testing = ["core", "extra", "testing"]
```

Schema rules (`#[serde(deny_unknown_fields)]`):
- `name: String` — non-empty repository identifier (`^[a-z0-9][a-z0-9._-]*$`).
- `layout: RepoLayout` — enum `{ Scan, ShardedV1 }`, defaults to `Scan`.
- `tiers: BTreeMap<String, Vec<String>>` — optional (defaults to empty). Every tier listed in a value vector MUST also exist as a key in `tiers`; otherwise `repo.toml` parsing fails with `WrightError::ValidationError`.

If `repo.toml` is absent in a root directory, that root behaves as an unnamed `layout = "scan"` directory with no tier policy. This guarantees 100% backward compatibility for existing and ad-hoc plan directories.

### 3.3 Deterministic Sharded Layout (`sharded-v1`)

Define the pure function `shard_for(name: &str) -> &str`:
- If `name.len() >= 2`, return `&name[..2]`.
- Otherwise (`name.len() == 1`), return `name`.

Examples:
- `procps-ng` -> `plans/pr/procps-ng/plan.toml`
- `go` -> `plans/go/go/plan.toml`
- `r` -> `plans/r/r/plan.toml`

In a root with `layout = "sharded-v1"`:
1. **Canonical path**: `<root>/plans/<shard_for(name)>/<name>/plan.toml`.
2. **O(1) point lookup**: Looking up a plan by `name` checks `<root>/plans/<shard_for(name)>/<name>/plan.toml` via direct filesystem `is_file()` — **no directory walk**. If the file exists, verify its declared `name` matches the requested `name` (if it mismatches, return `WrightError::ValidationError`).
3. **Full enumeration** (for `names()`, `paths()`, `load_all()`, `wright lint`, `wright graph`): Walk `<root>/plans` at bounded depth (`<shard>/<name>/plan.toml`, depth 3) or standard `WalkDir` under `<root>/plans`. Any `plan.toml` whose path does not match `<root>/plans/<shard_for(name)>/<name>/plan.toml` is reported as a layout violation by `wright lint`.

### 3.4 Discovery, Duplicate Detection, and Precedence (`PlanIndex`)

Refactor `PlanIndex` in `crates/wright-plan/src/discovery.rs` with the following exact semantics:

1. **Ordered roots**: `plan_dirs` is ordered from **highest precedence to lowest precedence** (`plans_dir` first, then `extra_plans_dirs` in configured order, matching `crates/wright-resolve/src/resolver.rs`).
2. **Hard error on intra-root duplicates**:
   - Within any single root directory, if two `plan.toml` files declare the same `name`, `PlanIndex::discover` MUST return `Err(WrightError::ValidationError(...))` listing both file paths. Never silently overwrite.
3. **Explicit shadowing across roots**:
   - If a plan `name` exists in root A and also in a lower-precedence root B, root A wins.
   - `PlanIndex` MUST record shadowed occurrences (e.g. `shadowed: HashMap<String, Vec<PathBuf>>` or equivalent) so `wright lint` can report cross-root shadowing without failing normal builds.
4. **Lazy O(1) point lookup for `sharded-v1` roots**:
   - Provide `PlanIndex::open(plan_dirs: &[PathBuf]) -> Result<Self>` (or make `PlanIndex::discover` lazy per root type):
     - For `sharded-v1` roots: do **not** walk the filesystem on construction; resolve `path_for(name)` / `manifest_for(name)` directly via `shard_for(name)` in O(1), caching hits in `entries`.
     - For `scan` roots: scan once (with intra-root duplicate detection) as before.
     - On bulk operations (`names()`, `paths()`, `load_all()`, `len()`, `is_empty()`): materialize any unmaterialized `sharded-v1` roots once and cache the result.
   - Keep `PlanIndex::from_entries` working for existing unit tests.

> **KISS check**: Do not change caller signatures across the workspace unnecessarily. If `PlanIndex::discover(plan_dirs)` itself uses lazy `sharded-v1` lookup + eager `scan` indexing (and materializes `sharded-v1` roots on `names()`/`paths()`/`load_all()`/`len()`/`is_empty()`), every existing caller automatically gains O(1) point lookup with zero API churn.

### 3.5 Optional Plan Metadata (`tier` and `tags`)

Add two optional fields to `PlanMetadata` (`crates/wright-plan/src/manifest.rs`) and its TOML parser (`crates/wright-plan/src/manifest/parse.rs`):

```toml
tier = "core"              # Option<String>, default None
tags = ["sys", "proc"]     # Vec<String>, default []
```

Validation rules:
- `tier`, if present, must be non-empty ASCII lowercase (`^[a-z0-9][a-z0-9_-]*$`).
- `tags`, if present, must contain non-empty ASCII lowercase tokens (`^[a-z0-9][a-z0-9_-]*$`), with no duplicates.
- Existing `plan.toml` files omitting `tier` and `tags` remain completely valid.

### 3.6 Static Lint Checks (`wright lint`)

Add the following checks (wire into existing lint pipeline in `crates/wright-plan/src/lint.rs` and `crates/wright-resolve` / CLI lint command):

1. **Directory name matches `plan.name`** (all layouts):
   - If a plan file's parent directory name does not equal `manifest.metadata.name`, emit a `Warning` (in `scan` roots) or `Error` (in `sharded-v1` roots).
2. **Sharded path conformance** (`sharded-v1` roots only):
   - Every `plan.toml` under `<root>/plans/` must live at `<root>/plans/<shard_for(name)>/<name>/plan.toml`; otherwise emit a lint error.
3. **Tier policy enforcement** (only for roots whose `repo.toml` defines non-empty `[tiers]`):
   - If a plan omits `tier`, emit a lint warning.
   - If a plan declares a `tier` not present in `repo.toml`'s `[tiers]`, emit a lint error.
   - For every dependency (`build_deps`, `link_deps`, `runtime_deps`) whose resolved plan belongs to a repo with `[tiers]` and declares a `tier`, check that `dep_tier` is in `repo.tiers[plan_tier]`. If not, emit a lint error naming both plans and their tiers.
4. **Cross-root shadowing notice**:
   - Report shadowed plans across `plan_dirs` as a lint warning/info message naming the active path and the shadowed path(s).

---

## 4. Explicitly Out of Scope (Do Not Implement)

To uphold Occam's Razor and KISS, the implementer MUST NOT add any of the following in this change:

- **No namespace prefixes** (`category/plan`) in plan names, `plan.toml`, database schemas, or CLI target identifiers.
- **No `@repo` CLI syntax** in `crates/wright-actions/src/identify.rs` or `wright.toml` yet (only reserve `@` in name validation).
- **No `[[repos]]` config rewrite** in `wright-config` yet; continue using `plans_dir` + `extra_plans_dirs`.
- **No on-disk binary/SQLite plan index cache** (`plan-index.db`); `sharded-v1` O(1) stat lookup already removes startup scan overhead for point operations.
- **No forced migration** of existing plan directories; `layout = "scan"` remains the default when `repo.toml` is absent.

---

## 5. Implementation Map

| Crate / File | Responsibility |
| :--- | :--- |
| `crates/wright-plan/src/repo.rs` *(new)* | `RepoConfig`, `RepoLayout` (`Scan` / `ShardedV1`), `shard_for(name)`, `repo.toml` parsing & tier-graph self-validation |
| `crates/wright-plan/src/manifest.rs` & `manifest/parse.rs` | Add optional `tier: Option<String>` and `tags: Vec<String>` to `PlanMetadata` |
| `crates/wright-plan/src/manifest/validate.rs` | Enforce strict name charset (`^[a-z0-9][a-z0-9._+-]*$`) for plan/output names, plus `tier`/`tags` format validation |
| `crates/wright-plan/src/discovery.rs` | Root-aware `PlanIndex`: `repo.toml` loading, O(1) lazy point lookup for `sharded-v1`, hard error on intra-root duplicates, first-root-wins precedence + shadowing tracking |
| `crates/wright-plan/src/lint.rs` & `crates/wright-resolve/src/lib.rs` | Directory-name check, `sharded-v1` path check, tier dependency boundary check, cross-root shadowing diagnostics |
| `docs/reference/plan-manifest.md` | Document optional `tier`, `tags`, `repo.toml`, and `sharded-v1` layout |

---

## 6. Acceptance Criteria & Required Tests

The implementation is complete when all existing workspace tests pass (`cargo test`) and new unit/integration tests cover:

1. **Name validation**:
   - Accepts `procps-ng`, `g++`, `python3.12`, `gtk+3`, `r`.
   - Rejects `Core/procps`, `foo:bar`, `foo@repo`, `Procps`, `-bad`, `.bad`, empty string.
2. **`repo.toml` parsing & validation**:
   - Valid `sharded-v1` with `[tiers]`.
   - Invalid tier reference (e.g., `core = ["nonexistent"]`) fails cleanly.
   - Missing `repo.toml` defaults to `RepoLayout::Scan` with empty tiers.
3. **O(1) `sharded-v1` lookup & enumeration**:
   - `shard_for` handles 1-char (`r` -> `r`) and multi-char (`procps-ng` -> `pr`) names.
   - `path_for` / `manifest_for` resolves `plans/<shard>/<name>/plan.toml` without scanning unrelated directories.
   - Mismatched `name` inside a sharded `plan.toml` returns `ValidationError`.
   - `names()` / `load_all()` enumerates all plans in both `sharded-v1` and `scan` roots.
4. **Duplicate & precedence semantics**:
   - Two `plan.toml` files with the same `name` in the **same** root return an error mentioning both paths.
   - Same `name` across two **different** roots selects the earlier root in `plan_dirs` and records the shadowed path.
5. **Metadata & lint**:
   - `plan.toml` with and without `tier`/`tags` parses cleanly; duplicate or uppercase tags fail validation.
   - `wright lint` flags: mismatched directory name, misplaced `sharded-v1` file, unknown tier, `core` depending on `testing`, and cross-root shadowing.
6. **Documentation governance**:
   - `cargo test --test doc_governance` passes.

---

## Implementation Notes

Where the implementation settles points this specification left open:

- **Lookup API.** `PlanIndex::path_for` / `entry_for` return `Result<Option<_>>`: a `sharded-v1` lookup fails when the canonical file is unreadable or declares another name. Bulk views (`names`, `paths`, `len`, `is_empty`, shadowing, layout issues) live on `PlanIndex::catalog()`, materialized once. `from_entries` and `discover_plan_paths` were removed; nothing depended on them.
- **Misplaced sharded files are not indexed.** Enumeration indexes only files at their canonical location, so point lookup and full enumeration always agree; anything else is reported as `L006`.
- **Lookup input is validated** against the name rule before it is joined into a path, so arbitrary targets (`../x`) cannot escape a root.
- **Tier edges follow dependency resolution.** A bare name that is no plan but another plan's output resolves to its owner (ADR-0063), and `mvp.toml` overrides are checked like the base dependency fields. Tier names are compared against the depending plan's repository policy.
- **Folios belong to the repository** ([ADR-0067](0067-folios-live-in-plan-repositories.md)): `<root>/folios/<name>.toml`, layered with the same precedence as plans.
- **Default root is a repository.** `plans_dir` defaults to `/var/lib/wright/repo`, so the canonical path reads `/var/lib/wright/repo/plans/<shard>/<name>/plan.toml` rather than repeating `plans/plans`. The root holds the descriptor and anything else a repository carries (README, `.git`); only `plans/` is the shard tree.
- **`wright launch` mirrors into a sharded repository.** The target gets `<root>/var/lib/wright/repo` with `layout = "sharded-v1"`, the primary repository's name and `[tiers]`, and one `plans/<shard>/<name>/` per active host plan in precedence order (shadowed copies are not mirrored), whatever the host layout.
- **Repository-wide diagnostics** (`L006`, `L008`, `L009`) are reported on every `wright lint` run, whatever the targets; `L005` and `L007` apply to the linted plans.

---

## 7. Rejected Alternatives & Negative Knowledge

### Mandatory Category Namespaces (`category/plan`)
Rejected. Adds a third segment (`category/plan:output`) to every CLI command and dependency edge, turns recategorization into breaking renames requiring package-move tables, and does not prevent `/usr/bin` collisions on the deployed filesystem.

### Semantic Directory Trees Without Sharding (`plans/net/<name>/`)
Rejected as a long-term default. Causes perpetual bikeshedding over multi-domain packages (`curl`, `openssl`, `systemd`), breaks paths on recategorization, and still requires O(N) scans to locate a plan by name. (Note: `layout = "scan"` remains supported for small/local repos that prefer ad-hoc folders.)

### Separate Directories Per Tier (`plans/core/`, `plans/extra/`)
Rejected. Moving a plan from `testing` to `core` requires `git mv` (disrupting history and causing merge conflicts), whereas a `tier` metadata field makes promotion a 1-line diff while still enforcing the exact same dependency DAG constraint in `wright lint`.
