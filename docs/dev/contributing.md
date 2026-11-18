# Contributing

Contributions are welcome. This guide covers the local workflow the CI
pipeline enforces. Read it once before opening a pull request.

## Prerequisites

| Tool | Version | Notes |
|------|---------|-------|
| Rust | 1.88 or newer | `edition = "2024"` and the `zip` dependency require it |
| C toolchain | any | `cc` / `gcc` / `clang`, for vendored C deps |
| CMake | any | Builds `aws-lc-sys`, pulled in by the TLS transport |
| pkg-config | any | Locates system libraries at build time |

System libraries are needed for the non-vendored link steps:

```bash
sudo apt-get install -y libsqlite3-dev liblzma-dev libbz2-dev libzstd-dev \
  pkg-config cmake bubblewrap
```

The remaining vendored C dependencies (`zstd`, `lzma`, `sqlite` when the
system package is absent, and `aws-lc` for TLS) build with the C toolchain
and CMake; git operations use the pure-Rust `gix` crate, so no OpenSSL or
libgit2 build is involved.
`bubblewrap` is optional — integration tests that need namespace isolation
skip themselves when it is unavailable.

## Build

```bash
cargo build                          # debug
cargo build --release                # release, matches installed binary
```

The build script regenerates shell completions and man pages under
`target/completions/` and `target/man/` whenever `src/cli/` changes. Those
artifacts are not committed.

## Run tests

The workspace installs a single binary. Run the full workspace suite for
changes that cross crate boundaries:

```bash
cargo test --workspace               # all unit + integration tests
cargo test --test integration        # only tests/integration/
cargo test build_test                # filter by test name substring
cargo test -p wright-actions         # use cases, foundry, seal, and deploy
cargo test -p wright-resolve         # target resolution and build waves
cargo test -p wright-scheduler       # action graph and executor
cargo test -p wright-registry        # installed state and delivery transactions
cargo test -p wright-sandbox         # namespace and OverlayFS mechanics
cargo test -p wright-part            # archives and package validation
cargo test -p wright-plan            # plan parsing and discovery
cargo test -p wright-model           # domain values only
cargo test --test doc_governance     # links, firewall, root whitelist, ADR frontmatter
```

Tests that require namespace isolation call
`should_skip_isolation_test` and exit silently when the kernel or the
container denies `unshare`. Set `WRIGHT_REQUIRE_ISOLATION=1` to turn those
skips into failures; the nightly system job does this. No test contacts the
network: the `nginx` fixture only validates manifest structure and never
downloads the tarball.

The CLI system path (`install -> list -> files -> remove`) runs in a disposable
target root:

```bash
cargo test --test integration system_e2e_test -- --test-threads=1
```

Deeper checks run nightly rather than on every PR:

```bash
cargo llvm-cov --workspace --all-targets          # coverage floor in CI
cargo mutants                                     # scope in .cargo/mutants.toml
cargo +nightly fuzz run identifier_parse -- -seed_inputs=seeds/identifier_parse
cargo +nightly fuzz run plan_toml -- -seed_inputs=seeds/plan_toml
WRIGHT_REQUIRE_ISOLATION=1 cargo test --test integration isolation_test
```

## Code style

Two gates must pass before pushing:

```bash
cargo fmt --all                      # apply
cargo fmt --all -- --check           # CI mode: fails instead of writing
cargo clippy --workspace --all-targets -- -D warnings
cargo deny check                     # advisories, licenses, bans, registries
```

CI fails the build on any `clippy` warning, any `rustfmt` diff, or any
supply-chain policy violation. Install the supply-chain checker once with
`cargo install cargo-deny --locked`.

## Commit conventions

Use [Conventional Commits](https://www.conventionalcommits.org/) with a
module scope, matching existing history:

```
feat(foundry): narrow shallow git fetch to the requested ref
fix(build): stop full recompile on every rerun-if-changed miss
docs: record ADR-0024 — work-directory source names
chore(release): release version 5.3.10
```

Common scopes seen in history: `foundry`, `charge`, `part`, `launch`,
`build`, `owner`, `database`, `transaction`, `release`. Pick the module
the change lives in; omit the scope only for cross-cutting changes such
as `docs:`.

## Pull request workflow

1. Open the PR against `main`.
2. CI runs four jobs in parallel: `rustfmt`, `clippy`, `supply chain`,
   and `build & test`. All four must be green.
3. If the PR touches code with a corresponding documentation surface
   (see [Code-to-Doc Synchronization](standards/workflow.md#2-code-to-doc-synchronization)),
   state in the PR description whether the documentation was updated or why not.
4. Squash-merge on approval; the commit title becomes the changelog
   source for release notes.

## Documentation changes

Wright follows the Diátaxis framework with strict routing. Before
writing or moving any documentation:

1. Read the [Engineering Standards](standards/README.md).
2. Route the content with [Taxonomy](standards/taxonomy.md).
3. Match voice and formatting with [Style](standards/style.md).

Hard rules to keep in mind:

- `docs/adr/` records are durable. To change a decision, write a new ADR
  and mark the old one `superseded` with `superseded_by: ADR-NNNN`. See
  [ADR Standards](standards/adr.md).
- `CHANGELOG.md` entries are append-only. Do not edit released history;
  add under `Unreleased`.
- `crates/wright-registry/migrations/*.sql` are immutable. To change schema,
  add a new numbered migration.
- Do not link from user-facing docs (`docs/tutorials/`,
  `docs/how-to/`, `docs/reference/`, `docs/explanation/`) into
  `docs/dev/`. The reverse direction is fine.

Run `cargo test --test doc_governance` after moving or renaming
documentation; it fails on a dead link, an escaped firewall, or invalid ADR
frontmatter.

## Architecture context

New contributors should read these once to understand the lay of the
land before opening non-trivial PRs:

- [System Architecture Governance](standards/architecture.md) — crate
  layers, dependency direction, and architectural red-lines
- [Module Layout](module-layout.md) — where each subsystem lives
- [CLI Output & Tracing Design](tracing-output-design.md) — the
  Cargo-style output model every command must follow
- [Isolation Race Handling](isolation-pitfalls.md) — OverlayFS and
  ETXTBSY traps that bite sandboxed builds

Architectural decisions are recorded as ADRs under `docs/adr/`. Read the
recent ones before proposing changes to established subsystems; the
index at `docs/adr/index.md` lists every decision and its status.
