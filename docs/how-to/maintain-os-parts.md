# How to Maintain OS Parts

This guide defines a conservative maintenance policy for operating system part sets managed with Wright. The goal is stable systems over minimal rebuild cost.

Scope:
- This document is about maintaining OS parts in your distribution plan tree.
- This document is not about maintaining the `wright` tool itself.

## 1. Update Strategy: Start From User-Facing Tools

When planning updates, target parts that are closest to users first (top of the dependency chain), such as:

- CLIs users run directly
- Services users operate directly
- End-user applications

Do not start from low-level libraries unless there is a security fix, toolchain breakage, or another hard requirement.

Why:

- User-facing updates reflect real demand.
- Required library/toolchain updates are pulled in naturally.
- You avoid random churn in deep dependencies with no user impact.

## 2. Rebuild Strategy: Pessimistic Cascading Rebuilds

If part `X` changes, rebuild every part that links to `X`, including indirect dependents.

Example:

- `a` depends on `b`
- `b` depends on `c`
- If `c` changes, rebuild `b` and `a`

Even if a part does not appear to be directly affected, treat it as affected and rebuild anyway.

This pessimistic policy is intentionally conservative to reduce ABI and integration risk.

## 3. Recommended Commands

Build the changed part and force a full dependent cascade:

```bash
wright info <changed-part> --rdeps=all --rdeps-depth=0 | wright build --force
```

Build, seal, and install the resulting archives:

```bash
wright info <changed-part> --rdeps=all --rdeps-depth=0 > /tmp/wright-rebuild
wright build --force --seal $(cat /tmp/wright-rebuild)
sudo wright install --no-build --force $(cat /tmp/wright-rebuild)
```

When you also want a deep dependency refresh, include dependency force-rebuild:

```bash
wright info <changed-part> --deps=all --rdeps=all --deps-depth=0 --rdeps-depth=0 > /tmp/wright-rebuild
wright build --force --seal $(cat /tmp/wright-rebuild)
sudo wright install --no-build --force $(cat /tmp/wright-rebuild)
```

## 4. Practical Workflow

1. Choose the user-facing part you actually want to improve.
2. Update its plan/version/source as needed.
3. Run conservative rebuild with `wright info <part> --rdeps`, then `wright build --force --seal` and `sudo wright install --no-build --force`; switch to `--rdeps=all --rdeps-depth=0` only when the change is broader than link-ABI impact.
4. Install the sealed artifacts if this is a live system update.
5. Run health checks:

```bash
wright doctor
wright info <changed-part> --tree --rdeps
```

## 5. Tradeoff

This policy increases build time and compute usage, but gives stronger safety for rolling upgrades and long dependency chains.
