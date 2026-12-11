# How to Inspect a Dependency Tree

## Print the Forward Dependency Tree

```bash
wright info gtk4 --tree
```

This shows the forward dependency forest for `gtk4`.

## Show Reverse Dependents

```bash
wright info gtk4 --tree --rdeps
```

## Limit Depth

```bash
# Limit forward dependency depth
wright info gtk4 --tree --deps-depth=2

# Limit reverse dependent depth (e.g. 1-hop direct consumers)
wright info gtk4 --tree --rdeps-depth=1
```

## Filter by Dependency Type

```bash
wright info gtk4 --tree --deps=link
wright info gtk4 --tree --rdeps=link
```

## Pipe Plain Topological Plan Names

Omit `--tree` to print one plan name per line for shell pipelines:

```bash
wright info openssl --rdeps=link | wright build --force
```

See [`wright info`](../reference/cli-reference.md#wright-info-target) for the
full flag reference.
