use clap::Args;
use std::path::PathBuf;

#[cfg(with_handlers)]
use crate::cli::common::Context;
#[cfg(with_handlers)]
use crate::error::Result;

pub const LAUNCH_AFTER_HELP: &str = "\
Examples:
  wright launch --root /mnt/new --folio ./folios/core.toml
  wright launch --root /mnt/new --plans ./plans bash coreutils glibc
  wright launch --root /mnt/new --plans ./plans --folios ./folios @core
  wright launch --root /mnt/new @base @maintenance @desktop

Launch fills a target root from a folio manifest or from explicit plan
names.  --folio takes a single manifest path.  Positional arguments are
plan names, or folio names prefixed with '@' (resolved under --folios or
the configured folios_dir).  --plans and --folios are peer overrides.
Re-running on the same root converges drift rather than erroring.";

#[derive(Args, Debug)]
#[command(after_help = LAUNCH_AFTER_HELP)]
pub struct LaunchArgs {
    /// Path to a single folio manifest. Mutually exclusive with positional targets.
    #[arg(
        long,
        value_name = "FILE",
        conflicts_with_all = ["plans", "folios", "plan_targets"],
    )]
    pub folio: Option<PathBuf>,

    /// Override the plans search directory for this launch.
    #[arg(long, value_name = "DIR")]
    pub plans: Option<PathBuf>,

    /// Override the folios search directory for this launch.
    #[arg(long, value_name = "DIR")]
    pub folios: Option<PathBuf>,

    /// Plan names, or folio names prefixed with '@'.
    #[arg(value_name = "TARGET")]
    pub plan_targets: Vec<String>,

    /// Print deploy order and config actions without touching the target.
    #[arg(long, short = 'n')]
    pub dry_run: bool,

    /// Reforge and redeploy parts that already exist in the target root.
    #[arg(long, short = 'f')]
    pub force: bool,

    /// Wipe the forge workspace (source and working trees) before building,
    /// so plans that need forging are built from scratch. Unlike `--force`,
    /// this does not redeploy parts that are already present. Composable
    /// with `--force`.
    #[arg(long, short = 'c')]
    pub fresh: bool,

    /// Cold launch: transactionally purge the target root's source cache and
    /// CAS store (verified pinned http inputs are kept), then rebuild from
    /// freshly fetched sources. Host caches are untouched. Preview with `-n`.
    #[arg(long)]
    pub no_cache: bool,

    /// Target root directory to fill (required, e.g. /mnt/new).
    #[arg(long, required = true, value_name = "DIR")]
    pub root: Option<PathBuf>,

    /// Permit a plain directory that is not a mount point (image staging and
    /// tests). Production targets should be mounted first.
    #[arg(long)]
    pub allow_directory: bool,

    /// Permit a non-empty directory that is not already a Wright target.
    #[arg(long)]
    pub allow_nonempty: bool,

    /// Minimum free space required before launching, in MiB (0 disables).
    #[arg(long, default_value_t = 64, value_name = "MIB")]
    pub min_free_mib: u64,

    /// Fail if the target contains deployed plans outside the folio closure.
    #[arg(long)]
    pub exact: bool,

    /// Remove deployed plans outside the folio closure, then verify exactness.
    #[arg(long)]
    pub prune: bool,
}

#[cfg(with_handlers)]
pub async fn run(args: LaunchArgs, ctx: &Context<'_>) -> Result<()> {
    use crate::operations::launch::{LaunchRequest, LaunchSource, execute_launch};

    let source = match args.folio {
        Some(path) => LaunchSource::Folio(path),
        None => LaunchSource::Targets {
            plans_dir: args.plans,
            folios_dir: args.folios,
            targets: args.plan_targets,
        },
    };

    execute_launch(
        LaunchRequest {
            source,
            dry_run: args.dry_run,
            force: args.force,
            fresh: args.fresh,
            no_cache: args.no_cache,
            allow_directory: args.allow_directory,
            allow_nonempty: args.allow_nonempty,
            min_free_mib: args.min_free_mib,
            exact: args.exact,
            prune: args.prune,
        },
        ctx.config(),
        &ctx.db_path,
        &ctx.root_dir,
        ctx.verbose,
        ctx.quiet,
    )
    .await
}
