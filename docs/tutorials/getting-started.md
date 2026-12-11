# Getting Started

## Prerequisites

- Rust stable
- Linux x86_64
- Linux namespaces and OverlayFS support
- `bash`
- a C compiler for the sample plan

## Build

```bash
git clone <repo-url>
cd wright
cargo build --release
sudo install -m755 target/release/wright /usr/bin/   # or: scripts/install.sh
```

## Mental Model

- `wright build` turns plans into staging directories (and with `--seal`, into local `.wright.tar.zst` part archives).
- `wright install` is the primary source-first workflow: fetch, build, seal, and deploy plans onto the live system (or pass `--no-build` / `.wright.tar.zst` paths to deploy pre-built archives directly).

## First Part

Create `plans/hello/plan.toml`:

```toml
name = "hello"
version = "1.0.0"
release = 1
description = "Hello World test part"
license = "MIT"
arch = "x86_64"

[pipeline.prepare]
isolation = "none"
script = """
cat > hello.c << 'EOF'
#include <stdio.h>
int main() { printf("Hello, wright!\\n"); return 0; }
EOF
"""

[pipeline.compile]
isolation = "none"
script = "gcc -o hello hello.c"

[pipeline.staging]
isolation = "none"
script = "install -Dm755 hello ${STAGING_DIR}/usr/bin/hello"
```

You now have one plan directory, and the pipeline scripts can use `${NAME}` /
`${VERSION}` for plan metadata.

Build and install it with the source-first combo command:

```bash
wright install plans/hello
```

Or separate building and deploying:

```bash
wright build --seal plans/hello
sudo wright install --no-build plans/hello
```

## Verify and Remove

```bash
wright list --long
wright info hello --files
wright doctor hello
wright remove hello
```

## Next

- [Usage Guide](../tutorials/first-steps.md)
- [CLI Reference](../reference/cli-reference.md)
- [Configuration](../reference/configuration.md)
- [How to Write a Plan](../how-to/write-a-plan.md)
