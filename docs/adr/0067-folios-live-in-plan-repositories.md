---
id: ADR-0067
title: "Folios live in plan repositories"
status: accepted
date: 2026-11-29
scope: [core/plan, core/resolve, cli, config]
superseded_by: null
negative_knowledge: true
---

# ADR-0067: Folios Live in Plan Repositories

- Status: Accepted (implemented)
- Date: 2026-11-29
- Amends: [ADR-0015](0015-folio-manifest-replaces-pack.md) (folio location), [ADR-0066](0066-scalable-plan-repository-architecture.md) (repository contents)

## Context

[ADR-0015](0015-folio-manifest-replaces-pack.md) placed folios in their own
`folios_dir`, a peer of `plans_dir`, and never searched for them under
`plans_dir`. At the time, `plans_dir` *was* the plan tree, so nesting folios
inside it would have mixed system recipes into a tree walked for plans.

[ADR-0066](0066-scalable-plan-repository-architecture.md) made every plan root
a repository: `repo.toml` plus a `plans/` shard tree. The root is no longer the
plan tree, so the reason for the peer rule no longer applies. Keeping folios
outside the repository now causes real problems:

1. **Silent drift.** A folio names plans. Renaming or dropping a plan breaks
   every folio that lists it, but plans and folios were versioned (or not)
   separately, and nothing checked the references until `wright launch` ran.
2. **No unit of distribution.** A repository could not ship the system profiles
   (`@base`, `@desktop`) that its plans exist to build.
3. **No layering.** Plans layer across `plans_dir` and `extra_plans_dirs`;
   folios came from one directory, so an overlay repository could not carry its
   own folios.

## Decision

### Location and precedence

A folio is `<root>/folios/<name>.toml` in any plan root (`plans_dir`, then
`extra_plans_dirs` in order), next to `repo.toml` and `plans/`:

```text
/var/lib/wright/repo/
├── repo.toml
├── plans/<shard>/<name>/plan.toml
└── folios/<name>.toml
```

`@name` resolves to the first root that has `folios/<name>.toml`, the same rule
as plans. `wright launch --plans <DIR>` names a repository searched before the
configured roots, for both its plans and its folios.

### Identity

A folio name follows the flat plan-name rule (`[a-z0-9][a-z0-9._+-]*`) and is
checked before it is joined into a path. A folio file must declare the name it
is referenced by (`[folio].name` equals the file stem).

### Purity and integrity (`wright lint`)

- **L008** (warning): a folio in a higher-precedence root shadows one in a later
  root.
- **L010** (error): an entry in `folios/` that is not a `<valid-name>.toml` file.
- **L011** (error): a folio that does not parse, whose `name` differs from its
  file stem, or that lists a plan missing from the index.

### Launch

`wright launch` mirrors every active folio into the target repository's
`folios/`, pruning folios that no longer exist on the host. A `--folio FILE`
outside the repositories is mirrored as `<declared name>.toml` and overrides
a repository folio of that name, since it is the one that built the system.
The build itself resolves plans from the same ordered roots the launch
resolved, `--plans` first.

### Configuration

`general.folios_dir` and `wright launch --folios` are removed. Configuration is
strict: unknown keys in any section are rejected, so a stale `folios_dir` fails
loudly instead of being ignored. Environment overrides take the form
`WRIGHT_<SECTION>__<KEY>` (for example `WRIGHT_GENERAL__PLANS_DIR`); variables
without the double underscore, such as `WRIGHT_LOG` and `WRIGHT_ROOT`, are not
configuration.

## Consequences

- One repository is one self-contained unit: plans, folios, and descriptor,
  versioned and mirrored together.
- Folio references are checked by `wright lint` against the plan index.
- Breaking: existing `folios_dir` trees must move to `<plans_dir>/folios/`, and
  configs naming `folios_dir` must drop it.

## Rejected Alternatives

### Keep `folios_dir` as a peer

Rejected. It preserves the drift and distribution problems above to protect a
separation whose reason ADR-0066 removed. A machine-local folio belongs in a
small local repository listed in `extra_plans_dirs`, which layers correctly.

### Keep `folios_dir` as an extra folio search path

Rejected. A second search mechanism with its own precedence rules duplicates
root layering for no capability that a local repository does not already give.

### Folios inside the shard tree (`plans/<shard>/<name>.toml`)

Rejected. Folios are not plans; mixing them into the shard tree would make every
enumeration distinguish two file kinds and would break the "only plans under
`plans/`" invariant that `L006` enforces.
