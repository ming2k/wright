use clap::Args;
#[cfg(with_handlers)]
use std::path::PathBuf;

#[cfg(with_handlers)]
use crate::cli::common::{Context, map_domain, map_match_policy};
use crate::cli::common::{DomainArg, MatchPolicyArg};
#[cfg(with_handlers)]
use crate::error::{Result, WrightError};
#[cfg(with_handlers)]
use crate::operations::info::deps::DepsRequest;
#[cfg(with_handlers)]
use crate::resolve::{DepDomain, MatchPolicy};

const WRIGHT_INFO_AFTER_HELP: &str = "\
Examples:
  wright info zlib                     # compact target overview
  wright info zlib --files             # files owned by zlib
  wright info zlib --plan              # recorded sealed plan.toml snapshot
  wright info zlib --history           # transaction history for zlib
  wright info --history                # global transaction history
  wright info /usr/lib/libz.so.1       # auto-detected file owner lookup
  wright info zlib --deps --tree       # forward dependency forest
  wright info openssl --rdeps=link     # reverse link dependents (pipe-friendly)";

#[derive(Args)]
#[command(
    long_about = "Inspect targets, file ownership, sealed plan snapshots, transaction history, and dependency graphs.\n\n\
                  Without mode flags, filesystem paths (starting with `/`, `./`, or `../`) look up \
                  the owning part while plan/output identifiers print a compact overview. Use \
                  `--files`, `--plan`, `--history`, `--owner`, or `--deps`/`--rdeps`/`--tree` to \
                  select a specific view.",
    after_help = WRIGHT_INFO_AFTER_HELP
)]
pub struct InfoArgs {
    /// Plan/output targets (`plan`, `plan:*`, `output`, `plan:output`) or file paths
    #[arg(value_name = "TARGET")]
    pub targets: Vec<String>,

    /// List files recorded as owned by the target
    #[arg(long, conflicts_with_all = ["plan", "history", "owner", "deps", "rdeps", "tree", "deps_depth", "rdeps_depth"])]
    pub files: bool,

    /// Print the sealed plan.toml snapshot recorded for the target
    #[arg(long, conflicts_with_all = ["files", "history", "owner", "deps", "rdeps", "tree", "deps_depth", "rdeps_depth"])]
    pub plan: bool,

    /// Show transaction history (global when no target is given)
    #[arg(long, conflicts_with_all = ["files", "plan", "owner", "deps", "rdeps", "tree", "deps_depth", "rdeps_depth"])]
    pub history: bool,

    /// Look up which deployed part owns each given file path
    #[arg(long, conflicts_with_all = ["files", "plan", "history", "deps", "rdeps", "tree", "deps_depth", "rdeps_depth"])]
    pub owner: bool,

    /// Expand forward dependencies by relationship domain
    #[arg(
        short = 'd',
        long,
        value_enum,
        num_args = 0..=1,
        default_missing_value = "all"
    )]
    pub deps: Option<DomainArg>,

    /// Expand reverse dependents by relationship domain
    #[arg(
        short = 'r',
        long,
        value_enum,
        num_args = 0..=1,
        default_missing_value = "link"
    )]
    pub rdeps: Option<DomainArg>,

    /// Render the resolved dependency graph as a visual forest
    #[arg(long, short = 't', conflicts_with = "json")]
    pub tree: bool,

    /// Filter resolved plans by installed state; may be repeated
    #[arg(long = "match", value_enum)]
    pub match_policies: Vec<MatchPolicyArg>,

    /// Maximum depth for forward dependency expansion (`0` means unlimited)
    #[arg(long, value_name = "N", num_args = 0..=1, default_missing_value = "0")]
    pub deps_depth: Option<usize>,

    /// Maximum depth for reverse dependency expansion (`0` means unlimited)
    #[arg(long, value_name = "N", num_args = 0..=1, default_missing_value = "1")]
    pub rdeps_depth: Option<usize>,

    /// Emit machine-readable JSON output
    #[arg(long)]
    pub json: bool,
}

#[cfg(with_handlers)]
fn looks_like_file_path(arg: &str) -> bool {
    if !(arg.starts_with('/') || arg.starts_with("./") || arg.starts_with("../")) {
        return false;
    }
    // A directory containing `plan.toml` is a local plan target, not a file
    // ownership lookup (e.g. `wright info ./plans/zlib`).
    !std::path::Path::new(arg).join("plan.toml").is_file()
}

#[cfg(with_handlers)]
pub async fn run(args: InfoArgs, ctx: &Context<'_>) -> Result<()> {
    if args.history {
        if args.targets.len() > 1 {
            return Err(WrightError::ValidationError(
                "`wright info --history` accepts at most one target".into(),
            ));
        }
        let db = ctx.open_read_only().await?;
        return crate::operations::info::history::execute_history(
            &db,
            args.targets.first().map(String::as_str),
            args.json,
        )
        .await;
    }

    if args.targets.is_empty() {
        return Err(WrightError::ValidationError(
            "no target specified (pass a plan, output, or file path, or use `--history` for global history)".into(),
        ));
    }

    if args.owner || (!args.files && !args.plan && !is_dep_mode(&args) && args.targets.iter().all(|t| looks_like_file_path(t))) {
        let db = ctx.open_read_only().await?;
        let paths: Vec<PathBuf> = args.targets.iter().map(PathBuf::from).collect();
        return crate::operations::info::owner::execute_owner(&db, &paths, args.json).await;
    }

    if args.files {
        if args.targets.len() != 1 {
            return Err(WrightError::ValidationError(
                "`wright info --files` expects a single target".into(),
            ));
        }
        let db = ctx.open_read_only().await?;
        return crate::operations::info::files::execute_files(&db, &args.targets[0], args.json)
            .await;
    }

    if args.plan {
        if args.targets.len() != 1 {
            return Err(WrightError::ValidationError(
                "`wright info --plan` expects a single target".into(),
            ));
        }
        let db = ctx.open_read_only().await?;
        let ledger_dir = crate::ledger::dir(ctx.config(), Some(&ctx.db_path));
        return crate::operations::info::plan::execute_plan(
            &db,
            &ledger_dir,
            &args.targets[0],
            args.json,
        )
        .await;
    }

    if is_dep_mode(&args) {
        let mut deps = args.deps.map(map_domain).unwrap_or_else(DepDomain::empty);
        let mut rdeps = args.rdeps.map(map_domain).unwrap_or_else(DepDomain::empty);
        if args.tree && deps.is_empty() && rdeps.is_empty() {
            deps = DepDomain::ALL;
        }
        if args.deps_depth.is_some() && deps.is_empty() {
            deps = DepDomain::ALL;
        }
        if args.rdeps_depth.is_some() && rdeps.is_empty() {
            rdeps = DepDomain::LINK;
        }

        let dep_match_policies = if args.deps_depth.is_some() {
            Some(vec![MatchPolicy::Outdated])
        } else {
            None
        };

        let match_policies = if args.match_policies.is_empty() {
            vec![MatchPolicy::All]
        } else {
            args.match_policies
                .into_iter()
                .map(map_match_policy)
                .collect()
        };

        return crate::operations::info::deps::execute_deps(
            DepsRequest {
                db_path: ctx.db_path.clone(),
                targets: args.targets,
                deps,
                rdeps,
                match_policies,
                dep_match_policies,
                deps_depth: args.deps_depth,
                rdeps_depth: args.rdeps_depth,
                tree: args.tree,
                json: args.json,
            },
            ctx.config(),
        )
        .await;
    }

    let db = ctx.open_read_only().await.ok();
    crate::operations::info::execute_info_overview(db.as_ref(), ctx.config(), &args.targets, args.json)
        .await
}

#[cfg(with_handlers)]
fn is_dep_mode(args: &InfoArgs) -> bool {
    args.deps.is_some()
        || args.rdeps.is_some()
        || args.tree
        || args.deps_depth.is_some()
        || args.rdeps_depth.is_some()
        || !args.match_policies.is_empty()
}
