use clap::Args;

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
  wright install ./zlib-1.3.1-1-x86_64.wright.tar.zst
  wright install --no-build zlib
  wright install zlib --force";

#[derive(Args)]
#[command(
    long_about = "Install targets onto the system.\n\n\
                  Targets may be plan names, plan directories, folio names prefixed with '@', \
                  or `.wright.tar.zst` part archive paths. Plan targets resolve missing forward \
                  dependencies, build what is needed, seal outputs, and deploy onto the target root.\n\n\
                  Passing `.wright.tar.zst` archive paths (or `--no-build` with plan/output names) \
                  deploys pre-built archives directly without invoking the builder.\n\n\
                  Already-installed up-to-date plans are skipped (use `--force` to rebuild and \
                  redeploy them). Already-installed outdated plans are rejected; use `wright upgrade` \
                  to update them.",
    after_help = WRIGHT_INSTALL_AFTER_HELP_FULL
)]
pub struct InstallArgs {
    /// Plan names, plan directories, '@folio' names, or `.wright.tar.zst` archive paths
    #[arg(value_name = "TARGET")]
    pub targets: Vec<String>,

    /// Expand forward dependencies: `link`, `runtime`, `build`, or `all`.
    /// Bare `--deps` means `all`; when omitted, all domains are followed.
    #[arg(
        short = 'd',
        long = "deps",
        value_enum,
        num_args = 0..=1,
        default_missing_value = "all",
        conflicts_with = "no_build"
    )]
    pub deps: Option<DomainArg>,

    /// Maximum depth for forward dependency expansion (`0` means unlimited).
    /// Bare `--deps-depth` defaults to `0`.
    #[arg(
        long,
        value_name = "N",
        num_args = 0..=1,
        default_missing_value = "0",
        conflicts_with = "no_build"
    )]
    pub deps_depth: Option<usize>,

    /// Deploy pre-built archives from `parts_dir` without forging or pulling dependencies
    #[arg(long, conflicts_with_all = ["fresh", "no_cache"])]
    pub no_build: bool,

    /// Skip runtime dependency warnings when deploying archives directly
    #[arg(long)]
    pub nodeps: bool,

    /// Force a from-scratch rebuild and redeploy even if matching parts
    /// already exist. Implies `--fresh` for plan installs.
    #[arg(long, short = 'f')]
    pub force: bool,

    /// Wipe the forge workspace (source and working trees) before building,
    /// so parts that need building are forged from scratch.
    #[arg(long, short = 'c')]
    pub fresh: bool,

    /// Cold install: transactionally purge the source cache and the CAS store
    /// (verified pinned http inputs are kept), then rebuild the selected plans
    /// from freshly fetched sources, bypassing all cached artifacts.
    #[arg(long)]
    pub no_cache: bool,

    /// Preview what would be built and deployed without making any changes
    #[arg(long, short = 'n')]
    pub dry_run: bool,

    /// Assume yes for the interactive transaction confirmation
    #[arg(long, short = 'y')]
    pub yes: bool,
}

#[cfg(with_handlers)]
fn is_archive_path(arg: &str) -> bool {
    arg.ends_with(".wright.tar.zst")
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
                "no targets received from stdin".into(),
            ));
        }
        return Err(WrightError::ForgeError(
            "no targets specified (pass plan names, '@folio', paths, or `.wright.tar.zst` archives)"
                .into(),
        ));
    }

    let archive_count = targets.iter().filter(|t| is_archive_path(t)).count();
    if archive_count > 0 && archive_count < targets.len() {
        return Err(WrightError::ValidationError(
            "cannot mix `.wright.tar.zst` archive paths and plan targets in the same `wright install` invocation"
                .into(),
        ));
    }

    // Direct archive deployment (`.wright.tar.zst` paths) or pre-built inventory
    // deployment (`--no-build`).
    if archive_count > 0 || args.no_build {
        if archive_count > 0 && (args.fresh || args.no_cache || args.deps.is_some() || args.deps_depth.is_some()) {
            return Err(WrightError::ValidationError(
                "`--fresh`, `--no-cache`, `--deps`, and `--deps-depth` cannot be used when installing `.wright.tar.zst` archives directly"
                    .into(),
            ));
        }
        return crate::operations::install::execute_archive_install(
            crate::operations::install::ArchiveInstallRequest {
                targets,
                force: args.force,
                nodeps: args.nodeps,
                explicit_paths: archive_count > 0,
                dry_run: args.dry_run,
                config: ctx.config(),
                db_path: &ctx.db_path,
                root_dir: &ctx.root_dir,
                part_store: &part_store,
            },
        )
        .await;
    }

    if args.nodeps {
        return Err(WrightError::ValidationError(
            "`--nodeps` only applies when installing `.wright.tar.zst` archives or using `--no-build`"
                .into(),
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
    fn install_rejects_removed_flags_and_aliases() {
        assert!(TestCli::try_parse_from(["install", "optics"]).is_ok());
        assert!(TestCli::try_parse_from(["install", "--no-build", "optics"]).is_ok());
        assert!(TestCli::try_parse_from(["install", "./optics-1.0-1-x86_64.wright.tar.zst"]).is_ok());
        assert!(TestCli::try_parse_from(["install", "optics", "--rdeps"]).is_err());
        assert!(TestCli::try_parse_from(["install", "optics", "--rdeps-depth=1"]).is_err());
        assert!(TestCli::try_parse_from(["install", "optics", "--no-inhibit-rebuild"]).is_err());
        assert!(TestCli::try_parse_from(["install", "optics", "--match=outdated"]).is_err());
        assert!(TestCli::try_parse_from(["install", "optics", "--deep"]).is_err());
        assert!(TestCli::try_parse_from(["install", "optics", "--upgrade-deps"]).is_err());
    }
}
