use std::path::Path;

use crate::config::GlobalConfig;
use crate::resolve::{BuildPlanOptions, DepDomain, MatchPolicy};
use wright_part::store::LocalPartStore;

pub struct InstallRequest<'a> {
    pub targets: Vec<String>,
    /// Forward dependency domain to expand (empty = targets only).
    pub deps: DepDomain,
    /// Reverse-dependency (dependents) domain to expand for deployed parts
    /// (empty = no rdeps expansion).
    pub rdeps: DepDomain,
    pub match_policies: Vec<MatchPolicy>,
    pub dep_match_policies: Option<Vec<MatchPolicy>>,
    pub deps_depth: Option<usize>,
    pub rdeps_depth: Option<usize>,
    pub force: bool,
    /// Clear the forge workspace, including source/work trees. Distinct from
    /// `force`: `clean` forces a from-scratch forge without redeploying parts
    /// that are already converged. `force` implies clean.
    pub clean: bool,
    /// Cold build (ADR-0057): purge the source cache and the CAS store before
    /// building, and forbid every reuse decision for this invocation. Stronger
    /// than `clean`, which clears only the per-plan forge workspace. Unlike
    /// `force`, this does not redefine any existing flag.
    pub no_cache: bool,
    pub config: &'a GlobalConfig,
    pub db_path: &'a Path,
    pub root_dir: &'a Path,
    pub verbose: u8,
    pub quiet: bool,
    pub part_store: &'a LocalPartStore,
    /// Optional forge options. When provided, the install flow uses these
    /// instead of default BuildPlanOptions (used by `wright build`).
    pub build_opts: Option<BuildPlanOptions>,
    pub run_hooks: bool,
    /// Resolve and print the execution plan, then return without forging,
    /// sealing, or deploying anything.
    pub dry_run: bool,
    /// Skip the interactive transaction confirmation. Scripted and
    /// non-interactive invocations skip it automatically.
    pub assume_yes: bool,
    /// Pre-resolved build set preserving triggers and reasons.
    pub resolved_build_set: Option<crate::resolve::ResolvedBuildSet>,
    /// Inhibit reverse-dependency rebuilds when the updated package's physical
    /// ABI probe proves backward compatibility.
    pub inhibit_rebuild: bool,
    /// Reject targets that are already installed and outdated (enforcing the
    /// `wright install` vs `wright upgrade` boundary, ADR-0065).
    pub reject_outdated_targets: bool,
}
