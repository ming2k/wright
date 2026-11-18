use clap::Args;
use std::path::PathBuf;

#[cfg(with_handlers)]
use crate::cli::common::Context;
use crate::cli::common::DomainArg;
#[cfg(with_handlers)]
use crate::cli::common::map_domain;
#[cfg(with_handlers)]
use crate::error::{Result, WrightError};
#[cfg(with_handlers)]
use crate::resolve::DepDomain;

const WRIGHT_UPGRADE_AFTER_HELP: &str = "\
Examples:
  wright upgrade zlib
  wright upgrade zlib --no-rdeps
  wright upgrade zlib --deps-depth (or --deep)
  wright upgrade zlib --rdeps-depth=1 (or --impact=1)
  wright upgrade zlib --deep --impact=1
  wright upgrade zlib --force --rdeps=all --rdeps-depth=0
  wright upgrade all
  wright upgrade all --dry-run
  wright upgrade all --fresh
  wright upgrade all --force
  wright upgrade all --no-cache
  wright upgrade all --no-cache --dry-run";

#[derive(Args)]
#[command(
    long_about = "Upgrade plans to the latest version.\n\nWhen given plan names, `wright` checks if the plan has a newer version than what is deployed, then resolves, forges, seals, and deploys it along with any installed parts that link-depend on it (to ensure ABI consistency). Use `--deps-depth` (or `--deep`) to recursively upgrade its entire forward dependency chain bottom-up. Use `--rdeps-depth=1` (or `--impact=1`) to restrict reverse dependency rebuilds to 1-hop direct consumers. Use `all` to check every installed plan for updates.\n\nFor archive-based upgrades, use `wright merge --force`.",
    after_help = WRIGHT_UPGRADE_AFTER_HELP
)]
pub struct UpgradeArgs {
    /// Plan names to upgrade, or `all` to upgrade all outdated plans
    #[arg(required = true, value_name = "TARGET")]
    pub targets: Vec<String>,

    /// Force rebuild and redeploy even if the plan version matches
    #[arg(long, short = 'f')]
    pub force: bool,

    /// Wipe the forge workspace (source and working trees) before building,
    /// so plans that need an upgrade are forged from scratch. Unlike
    /// `--force`, this does not redeploy plans that are already up to date.
    /// Composable with `--force`.
    #[arg(long, short = 'c')]
    pub fresh: bool,

    /// Cold rebuild: transactionally purge the source cache and the CAS store
    /// (verified pinned http inputs are kept), then rebuild every selected plan
    /// from freshly fetched sources, bypassing all derived reuse. `all` selects
    /// every installed plan. Stronger than `--fresh`, which clears only the
    /// per-plan forge workspace. Combine with `--dry-run` to preview what would
    /// be purged.
    #[arg(long)]
    pub no_cache: bool,

    /// Preview what would be rebuilt and deployed without making any changes
    #[arg(long, short = 'n')]
    pub dry_run: bool,

    /// Maximum depth for forward dependency expansion (`0` means unlimited, upgrading entire bottom-up chain).
    /// Bare `--deps-depth` or `--deep` defaults to `0`.
    #[arg(
        long,
        value_name = "N",
        num_args = 0..=1,
        default_missing_value = "0",
        alias = "deep",
        alias = "upgrade-deps"
    )]
    pub deps_depth: Option<usize>,

    /// Reverse dependency domain to expand for ABI-safe rebuilds (defaults to `link`).
    /// Bare `--rdeps` means `link`. Use `--no-rdeps` to disable reverse expansion.
    #[arg(
        short = 'r',
        long = "rdeps",
        value_enum,
        num_args = 0..=1,
        default_missing_value = "link",
        conflicts_with = "no_rdeps"
    )]
    pub rdeps: Option<DomainArg>,

    /// Do not expand or rebuild reverse-dependency consumers; upgrade only the
    /// requested targets (and required forward dependencies).
    #[arg(
        long,
        conflicts_with_all = ["rdeps", "rdeps_depth", "no_inhibit_rebuild"]
    )]
    pub no_rdeps: bool,

    /// Maximum depth for reverse dependency expansion (`0` means unlimited).
    /// Sets the impact blast radius (e.g. `1` rechecks direct consumers only).
    /// Bare `--rdeps-depth` or `--impact` defaults to `1`.
    #[arg(
        long,
        value_name = "N",
        num_args = 0..=1,
        default_missing_value = "1",
        alias = "impact"
    )]
    pub rdeps_depth: Option<usize>,

    /// Alternate root directory for file operations
    #[arg(long)]
    pub root: Option<PathBuf>,

    /// Do not inhibit reverse-dependency rebuilds even if physical ABI probe proves backward compatibility
    #[arg(long)]
    pub no_inhibit_rebuild: bool,

    /// Proceed without interactive confirmation
    #[arg(long, short = 'y')]
    pub yes: bool,
}

/// Reverse-dependency expansion actually requested by the operator (ADR-0065).
///
/// `--no-rdeps` wins over the default `link` domain and drops the depth, which
/// is meaningless without an expansion. A bare `--rdeps` maps to `link`.
#[cfg(with_handlers)]
fn effective_rdeps(args: &UpgradeArgs) -> (DepDomain, Option<usize>) {
    if args.no_rdeps {
        (DepDomain::empty(), None)
    } else {
        (
            args.rdeps.map(map_domain).unwrap_or(DepDomain::LINK),
            args.rdeps_depth,
        )
    }
}

#[cfg(with_handlers)]
pub async fn run(args: UpgradeArgs, ctx: &Context<'_>) -> Result<()> {
    use std::io::IsTerminal;
    let part_store = ctx.part_store()?;
    let _lock = if args.dry_run {
        None
    } else {
        Some(ctx.exclusive_command_lock()?)
    };

    // Cold upgrades purge shared caches, so they must also exclude ordinary
    // builds, which hold only the `build` lock. Lock order is `wright` then
    // `build` (ADR-0057).
    let _build_lock = if args.no_cache {
        Some(
            crate::util::lock::acquire_lock(
                &crate::util::lock::lock_dir_from_db(&ctx.db_path),
                crate::util::lock::LockIdentity::Command("build"),
                crate::util::lock::LockMode::Exclusive,
            )
            .map_err(|e| WrightError::context("failed to acquire cold-build cache lock", e))?,
        )
    } else {
        None
    };

    let (rdeps, rdeps_depth) = effective_rdeps(&args);

    crate::operations::upgrade::execute_upgrade(
        args.targets,
        args.force,
        args.fresh,
        args.no_cache,
        args.dry_run,
        args.yes || !std::io::stdin().is_terminal(),
        rdeps,
        args.deps_depth,
        rdeps_depth,
        args.no_inhibit_rebuild,
        ctx.config(),
        &ctx.db_path,
        &ctx.root_dir,
        ctx.verbose,
        ctx.quiet,
        &part_store,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::UpgradeArgs;
    use clap::Parser;

    #[derive(Parser)]
    struct TestCli {
        #[command(flatten)]
        args: UpgradeArgs,
    }

    #[test]
    fn no_rdeps_parses_and_conflicts_with_rdeps_flags() {
        let parsed =
            TestCli::try_parse_from(["upgrade", "optics", "tessera", "--no-rdeps"]).unwrap();
        assert!(parsed.args.no_rdeps);
        assert!(parsed.args.rdeps.is_none());

        assert!(
            TestCli::try_parse_from(["upgrade", "optics", "--no-rdeps", "--rdeps=link"]).is_err()
        );
        assert!(
            TestCli::try_parse_from(["upgrade", "optics", "--no-rdeps", "--rdeps-depth=1"])
                .is_err()
        );
        assert!(
            TestCli::try_parse_from(["upgrade", "optics", "--no-rdeps", "--no-inhibit-rebuild"])
                .is_err()
        );
    }

    #[cfg(with_handlers)]
    #[test]
    fn no_rdeps_disables_reverse_expansion() {
        let disabled = TestCli::try_parse_from(["upgrade", "optics", "--no-rdeps"]).unwrap();
        let (rdeps, depth) = super::effective_rdeps(&disabled.args);
        assert!(
            rdeps.is_empty(),
            "expected no reverse expansion, got {rdeps:?}"
        );
        assert_eq!(depth, None);

        let default = TestCli::try_parse_from(["upgrade", "optics"]).unwrap();
        let (rdeps, depth) = super::effective_rdeps(&default.args);
        assert_eq!(rdeps, crate::resolve::DepDomain::LINK);
        assert_eq!(depth, None);

        let bare = TestCli::try_parse_from(["upgrade", "optics", "--rdeps"]).unwrap();
        let (rdeps, _) = super::effective_rdeps(&bare.args);
        assert_eq!(rdeps, crate::resolve::DepDomain::LINK);

        let scoped =
            TestCli::try_parse_from(["upgrade", "optics", "--rdeps-depth=2", "--rdeps=all"])
                .unwrap();
        let (rdeps, depth) = super::effective_rdeps(&scoped.args);
        assert_eq!(rdeps, crate::resolve::DepDomain::ALL);
        assert_eq!(depth, Some(2));
    }
}
