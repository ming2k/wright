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
use crate::operations::install::{InstallRequest, execute_install};
#[cfg(with_handlers)]
use crate::resolve::DepDomain;
#[cfg(with_handlers)]
use crate::util::stdin::collect_stdin_args;

const WRIGHT_INSTALL_AFTER_HELP_FULL: &str = "\
Examples:
  wright install zlib
  wright install zlib openssl
  wright install zlib --fresh
  wright install zlib --no-cache
  wright install ./plans/bash
  wright install @core
  wright install zlib --force";

#[derive(Args)]
#[command(
    long_about = "Install uninstalled plans to the local system.\n\nTargets may be plan names, plan directories, or folio names prefixed with '@'. Wright resolves requested targets, pulls in any missing forward dependencies (build, link, and runtime), forges what is needed in dependency waves, seals outputs, and merges each completed wave onto the live system.\n\nAlready-installed up-to-date plans are skipped (use `--force` to rebuild and redeploy them). Already-installed outdated plans are rejected; use `wright upgrade` to update them.",
    after_help = WRIGHT_INSTALL_AFTER_HELP_FULL
)]
pub struct InstallArgs {
    /// Plan names, plan directories, or folio names prefixed with '@'
    #[arg(value_name = "TARGET")]
    pub targets: Vec<String>,

    /// Expand forward dependencies: `link` follows ABI-sensitive link dependencies,
    /// `runtime` runtime dependencies, `build` build dependencies, `all` all of
    /// them. Bare `--deps` means `all`; when omitted, all domains are followed.
    #[arg(
        short = 'd',
        long = "deps",
        value_enum,
        num_args = 0..=1,
        default_missing_value = "all"
    )]
    pub deps: Option<DomainArg>,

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

    /// Force a from-scratch rebuild and redeploy even if matching parts
    /// already exist. Implies `--fresh`.
    #[arg(long, short = 'f')]
    pub force: bool,

    /// Wipe the forge workspace (source and working trees) before building,
    /// so parts that need building are forged from scratch. Unlike `--force`,
    /// this does not redeploy parts that are already up to date. Composable
    /// with `--force`.
    #[arg(long, short = 'c')]
    pub fresh: bool,

    /// Cold install: transactionally purge the source cache and the CAS store
    /// (verified pinned http inputs are kept), then rebuild the selected plans
    /// from freshly fetched sources, bypassing all cached artifacts. Stronger
    /// than `--fresh`, which clears only the per-plan forge workspace. Combine
    /// with `--dry-run` to preview what would be purged.
    #[arg(long)]
    pub no_cache: bool,

    /// Preview what would be forged and deployed without making any changes
    #[arg(long, short = 'n')]
    pub dry_run: bool,

    /// Assume yes for the interactive transaction confirmation
    #[arg(long, short = 'y')]
    pub yes: bool,

    /// Alternate root directory for file operations
    #[arg(long)]
    pub root: Option<PathBuf>,
}

#[cfg(with_handlers)]
pub async fn run(args: InstallArgs, ctx: &Context<'_>) -> Result<()> {
    let part_store = ctx.part_store()?;
    let _lock = if args.dry_run {
        None
    } else {
        Some(ctx.exclusive_command_lock()?)
    };

    let targets = collect_stdin_args(args.targets)?;
    if targets.is_empty() {
        use std::io::IsTerminal;
        if !std::io::stdin().is_terminal() {
            return Err(WrightError::ForgeError(
                "no targets received from stdin; did the resolve succeed?".into(),
            ));
        }
        return Err(WrightError::ForgeError(
            "no targets specified (pass plan names, folio names prefixed with '@', or paths as arguments or via stdin)".into(),
        ));
    }

    // Cold installs purge shared caches, so they must also exclude ordinary
    // builds, which hold only the `build` lock. Take it only after target
    // validation, so an interactive stdin pipe does not hold it. Lock order is
    // `wright` then `build` (ADR-0057).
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

    let deps = args.deps.map(map_domain).unwrap_or(DepDomain::ALL);
    let dep_match_policies = if args.deps_depth.is_some() {
        if args.force {
            Some(vec![crate::resolve::MatchPolicy::All])
        } else {
            Some(vec![crate::resolve::MatchPolicy::Outdated])
        }
    } else {
        None
    };

    execute_install(InstallRequest {
        targets,
        deps,
        rdeps: DepDomain::empty(),
        match_policies: vec![crate::resolve::MatchPolicy::Missing],
        dep_match_policies,
        deps_depth: args.deps_depth,
        rdeps_depth: None,
        force: args.force,
        clean: args.fresh,
        no_cache: args.no_cache,
        config: ctx.config(),
        db_path: &ctx.db_path,
        root_dir: &ctx.root_dir,
        verbose: ctx.verbose,
        quiet: ctx.quiet,
        part_store: &part_store,
        build_opts: None,
        run_hooks: true,
        dry_run: args.dry_run,
        assume_yes: args.yes,
        resolved_build_set: None,
        inhibit_rebuild: false,
        reject_outdated_targets: true,
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::InstallArgs;
    use clap::Parser;

    #[derive(Parser)]
    struct TestCli {
        #[command(flatten)]
        args: InstallArgs,
    }

    #[test]
    fn install_rejects_removed_upgrade_flags() {
        assert!(TestCli::try_parse_from(["install", "optics"]).is_ok());
        assert!(TestCli::try_parse_from(["install", "optics", "--rdeps"]).is_err());
        assert!(TestCli::try_parse_from(["install", "optics", "--rdeps-depth=1"]).is_err());
        assert!(TestCli::try_parse_from(["install", "optics", "--no-inhibit-rebuild"]).is_err());
        assert!(TestCli::try_parse_from(["install", "optics", "--match=outdated"]).is_err());
    }
}
