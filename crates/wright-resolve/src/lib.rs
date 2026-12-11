//! Target resolution — the first step of a Delivery.
//!
//! Resolve discovers plan files, builds a name→path index, resolves user
//! targets to canonical `plan.toml` paths, expands dependency closures, and
//! constructs a `BuildExecutionPlan` — the batched DAG that the build step
//! executes inside the Foundry.
//!
//! This is step 1 of the four-step Delivery flow: resolve → build → seal → deploy.

/// Write one stdout line, treating a closed reader as normal termination.
///
/// Resolve reports are a data channel (`wright lint | head`); a broken pipe
/// must not panic or surface as an internal error.
pub(crate) fn write_stdout(args: std::fmt::Arguments<'_>) {
    use std::io::Write;

    let mut stdout = std::io::stdout().lock();
    let result = stdout
        .write_fmt(args)
        .and_then(|()| stdout.write_all(b"\n"))
        .and_then(|()| stdout.flush());
    match result {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => {
            std::process::exit(0);
        }
        Err(error) => panic!("failed printing to stdout: {error}"),
    }
}

macro_rules! outln {
    () => {
        $crate::write_stdout(format_args!(""))
    };
    ($($arg:tt)*) => {
        $crate::write_stdout(format_args!($($arg)*))
    };
}
pub(crate) use outln;

mod bootstrap;
pub mod error;
mod graph;
mod resolver;

pub(crate) use ResolveError as WrightError;
pub use error::{ResolveError, Result, ResultExt};
pub use resolver::{folio_search_dirs, plan_search_dirs, resolve_targets, setup_part_store};
pub use wright_config::GlobalConfig;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use tracing::info;
use wright_model::pipeline::{CausalOrigin, DepKind, ResolutionGroup};
use wright_model::version;
use wright_plan::manifest::PlanManifest;
use wright_registry::database::{InstalledDb, ReadOnlyDb};

use bootstrap::inject_bootstrap_passes;
use graph::{
    build_dep_map, construction_plan_batches, construction_plan_label, expand_missing_dependencies,
    expand_rebuild_deps,
};

#[derive(Debug, Clone)]
pub struct BuildExecutionPlan {
    name_to_path: HashMap<String, PathBuf>,
    deps_map: HashMap<String, Vec<String>>,
    build_set: HashSet<String>,
    bootstrap_excluded: HashMap<String, Vec<String>>,
    rebuild_reasons: HashMap<String, RebuildReason>,
    batches: Vec<Vec<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuildResourceSummary {
    pub total_cpus: usize,
    pub concurrent_tasks: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchPolicy {
    Missing,
    Outdated,
    Installed,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DependentsMode {
    #[default]
    None,
    Link,
    Runtime,
    Forge,
    All,
}

/// Bit-flag domain for selecting which dependency fields to traverse.
///
/// Used by dependency resolution to flexibly combine build, link, and
/// runtime dependency expansion.  Multiple domains can be OR'd together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DepDomain(u8);

impl Default for DepDomain {
    fn default() -> Self {
        Self::empty()
    }
}

impl DepDomain {
    pub const BUILD: Self = Self(1 << 0);
    pub const LINK: Self = Self(1 << 1);
    pub const RUNTIME: Self = Self(1 << 2);
    pub const ALL: Self = Self(0b111);

    pub fn empty() -> Self {
        Self(0)
    }

    pub fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    pub fn from_dependents_mode(mode: DependentsMode) -> Self {
        match mode {
            DependentsMode::None => Self::empty(),
            DependentsMode::Link => Self::LINK,
            DependentsMode::Runtime => Self::RUNTIME,
            DependentsMode::Forge => Self::BUILD,
            DependentsMode::All => Self::ALL,
        }
    }

    pub fn from_modes(modes: &[DependentsMode]) -> Self {
        let mut result = Self::empty();
        for mode in modes {
            result.insert(Self::from_dependents_mode(*mode));
        }
        result
    }
}

/// Options for dependency/dependent resolution (`wright info --deps`/`--rdeps`).
#[derive(Debug, Clone, Default)]
pub struct ResolveOptions {
    pub deps: DepDomain,
    pub rdeps: DepDomain,
    pub match_policies: Vec<MatchPolicy>,
    /// Match policies specifically for forward-expanded dependencies.
    /// When None, defaults to `[MatchPolicy::Missing]`, containing update propagation.
    pub dep_match_policies: Option<Vec<MatchPolicy>>,
    /// Maximum forward dependency traversal depth; 0 or None means unlimited.
    pub deps_depth: Option<usize>,
    /// Maximum reverse dependent traversal depth; 0 or None means unlimited.
    pub rdeps_depth: Option<usize>,
    pub include_targets: bool,
    pub preserve_targets: bool,
}

/// Options for a build run.
#[derive(Debug, Clone, Default)]
pub struct BuildPlanOptions {
    pub stages: Vec<String>,
    pub force_stage: Vec<String>,
    pub until_stage: Option<String>,
    pub fetch_only: bool,
    pub clean: bool,
    pub force: bool,
    /// Cold build (ADR-0057): purge shared caches and forbid every reuse
    /// decision for this invocation. Implies `clean`, but not `force`.
    pub no_cache: bool,
    pub checksum: bool,
    pub skip_check: bool,
    pub verbose: bool,
    pub quiet: bool,
    pub mvp: bool,
    pub nproc_per_isolation: Option<u32>,
}

impl BuildPlanOptions {
    fn is_build_op(&self) -> bool {
        !self.checksum && !self.fetch_only
    }
}

pub fn plan_file_fingerprint(path: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};

    let mut hasher = Sha256::new();
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    hasher.update(canonical.to_string_lossy().as_bytes());
    hasher.update(b"\n-- plan.toml --\n");
    let content = std::fs::read(path).map_err(|e| {
        WrightError::context(
            format!("failed to read {} for plan fingerprint", path.display()),
            e,
        )
    })?;
    hasher.update(&content);

    let mvp_path = path.with_file_name("mvp.toml");
    if mvp_path.exists() {
        hasher.update(b"\n-- mvp.toml --\n");
        let mvp_content = std::fs::read(&mvp_path).map_err(|e| {
            WrightError::context(
                format!("failed to read {} for plan fingerprint", mvp_path.display()),
                e,
            )
        })?;
        hasher.update(&mvp_content);
    }

    Ok(format!("{:x}", hasher.finalize()))
}

pub fn resolve_explicit_plan_names(
    plan_dirs: &[PathBuf],
    targets: &[String],
) -> Result<HashSet<String>> {
    let index = wright_plan::discovery::PlanIndex::discover(plan_dirs)?;
    let paths = resolve_targets(targets, &index, plan_dirs)?;
    Ok(paths
        .iter()
        .filter_map(|p| PlanManifest::from_file(p).ok())
        .map(|m| m.metadata.name)
        .collect())
}

/// Outcome of [`resolve_build_set`]: the plan names to build plus, when
/// reverse-dependency expansion ran, why each pulled-in plan is rebuilt and
/// which rebuilt dependency triggered its inclusion.
#[derive(Debug, Clone, Default)]
pub struct ResolvedBuildSet {
    pub names: Vec<String>,
    pub rebuild_reasons: HashMap<String, RebuildReason>,
    pub rebuild_triggers: HashMap<String, String>,
    pub groups: HashMap<String, ResolutionGroup>,
    pub causal_origins: HashMap<String, CausalOrigin>,
    pub dfs_order: Vec<String>,
}

fn build_parent_chain(
    start: &str,
    parent_map: &HashMap<String, String>,
    roots: &HashSet<String>,
) -> Vec<String> {
    let mut chain = Vec::new();
    let mut visited = HashSet::new();
    let mut cur = start;
    loop {
        if !visited.insert(cur.to_string()) {
            break;
        }
        chain.push(cur.to_string());
        if roots.contains(cur) {
            break;
        }
        match parent_map.get(cur) {
            Some(parent) => cur = parent.as_str(),
            None => break,
        }
    }
    chain.reverse();
    chain
}

fn visit_dfs(
    node: &str,
    children_map: &HashMap<String, Vec<String>>,
    retained: &HashSet<String>,
    visited: &mut HashSet<String>,
    out: &mut Vec<String>,
) {
    if !visited.insert(node.to_string()) {
        return;
    }
    if retained.contains(node) {
        out.push(node.to_string());
    }
    if let Some(children) = children_map.get(node) {
        for child in children {
            visit_dfs(child, children_map, retained, visited, out);
        }
    }
}

/// Resolve a target set against the installed state in `db_path`.
///
/// Resolution is a read operation. It must never create or migrate a database:
/// a dry run, a query, and a launch against an empty target all rely on the
/// absence of a database meaning "nothing is installed". When `db_path` does
/// not exist, resolution therefore uses an empty in-memory registry and leaves
/// the filesystem untouched.
pub async fn resolve_build_set(
    config: &GlobalConfig,
    db_path: &Path,
    targets: Vec<String>,
    opts: ResolveOptions,
) -> Result<ResolvedBuildSet> {
    let plan_dirs = plan_search_dirs(config);
    let index = wright_plan::discovery::PlanIndex::discover(&plan_dirs)?;
    let plans_to_build = resolve_targets(&targets, &index, &plan_dirs)?;

    if plans_to_build.is_empty() {
        return Err(ResolveError::TargetNotFound(
            "No targets found matching the requested names.".to_string(),
        ));
    }

    let mut target_roots: Vec<String> = Vec::new();
    let mut target_root_set: HashSet<String> = HashSet::new();
    for path in &plans_to_build {
        if let Ok(m) = PlanManifest::from_file(path)
            && target_root_set.insert(m.metadata.name.clone())
        {
            target_roots.push(m.metadata.name);
        }
    }

    let plans_to_build: HashSet<PathBuf> = plans_to_build
        .into_iter()
        .filter_map(|p| p.canonicalize().ok().or(Some(p)))
        .collect();
    let original_plans = plans_to_build.clone();
    let mut plans_to_build = original_plans.clone();
    let mut rebuild_reasons = HashMap::new();
    let mut rebuild_triggers = HashMap::new();
    let mut parent_map: HashMap<String, String> = HashMap::new();
    let mut parent_kinds: HashMap<String, DepKind> = HashMap::new();
    let mut children_map: HashMap<String, Vec<String>> = HashMap::new();
    let mut groups: HashMap<String, ResolutionGroup> = HashMap::new();
    let mut causal_origins: HashMap<String, CausalOrigin> = HashMap::new();

    for name in &target_roots {
        rebuild_reasons.insert(name.clone(), RebuildReason::Explicit);
        groups.insert(name.clone(), ResolutionGroup::Targets);
        causal_origins.insert(name.clone(), CausalOrigin::Target);
    }

    let actual_deps_max = match opts.deps_depth {
        None | Some(0) => usize::MAX,
        Some(d) => d,
    };
    let actual_rdeps_max = match opts.rdeps_depth {
        None | Some(0) => usize::MAX,
        Some(d) => d,
    };

    {
        // Keep the in-memory fallback alive for the whole resolution block.
        let in_memory_db;
        let disk_db;
        let db: &ReadOnlyDb = if db_path.exists() {
            disk_db = ReadOnlyDb::open_read_only(db_path).await.map_err(|e| {
                ResolveError::context("failed to open database for dependency resolution", e)
            })?;
            &disk_db
        } else {
            in_memory_db = InstalledDb::open_in_memory().await.map_err(|e| {
                ResolveError::context("failed to create empty resolution database", e)
            })?;
            &in_memory_db
        };

        if !opts.deps.is_empty() {
            let dep_policies = opts
                .dep_match_policies
                .as_deref()
                .unwrap_or(&[MatchPolicy::Missing]);

            let dep_count = expand_missing_dependencies(
                &mut plans_to_build,
                &index,
                db,
                dep_policies,
                opts.deps,
                actual_deps_max,
                &config.build.stable_toolchain,
                &mut rebuild_reasons,
                &mut rebuild_triggers,
                &mut parent_map,
                &mut parent_kinds,
                &mut children_map,
            )
            .await?;
            if dep_count > 0 {
                info!(
                    "resolved {} {}",
                    dep_count,
                    if dep_count == 1 {
                        "dependency"
                    } else {
                        "dependencies"
                    }
                );
            }
            for (name, reason) in &rebuild_reasons {
                if *reason == RebuildReason::Transitive && !groups.contains_key(name) {
                    groups.insert(name.clone(), ResolutionGroup::Dependencies);
                    let direct_parent = parent_map
                        .get(name)
                        .or_else(|| rebuild_triggers.get(name))
                        .cloned()
                        .unwrap_or_default();
                    let chain = if direct_parent.is_empty() {
                        Vec::new()
                    } else {
                        build_parent_chain(&direct_parent, &parent_map, &target_root_set)
                    };
                    let root_target = chain.first().cloned();
                    let kind = parent_kinds.get(name).copied().unwrap_or(DepKind::Link);
                    causal_origins.insert(
                        name.clone(),
                        CausalOrigin::Dependency {
                            kind,
                            direct_parent,
                            target: root_target,
                        },
                    );
                }
            }
        }

        if !opts.match_policies.contains(&MatchPolicy::All) {
            let mut retained = HashSet::new();
            for path in plans_to_build {
                let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
                if opts.preserve_targets && original_plans.contains(&canonical) {
                    retained.insert(path);
                    continue;
                }
                if let Ok(m) = PlanManifest::from_file(&path) {
                    let is_target = original_plans.contains(&canonical);
                    let policies = if is_target {
                        &opts.match_policies
                    } else {
                        opts.dep_match_policies
                            .as_deref()
                            .unwrap_or(&[MatchPolicy::Missing])
                    };

                    if graph::dependency_matches_policy(&m.metadata.name, &index, db, policies)
                        .await
                        .unwrap_or(true)
                    {
                        retained.insert(path);
                    }
                } else {
                    retained.insert(path);
                }
            }
            plans_to_build = retained;
        }

        if !opts.rdeps.is_empty() {
            // Deployed plans, not parts: reverse-dependency expansion
            // reasons about plan names, and a plan's name need not appear
            // among deployed part names at all (multi-output plans).
            let mut installed_names: HashSet<String> = HashSet::new();
            for plan in db
                .list_plans()
                .await
                .context("failed to list deployed plans for dependents filter")?
            {
                if !db
                    .get_parts_by_plan_id(plan.id)
                    .await
                    .context("failed to list plan outputs")?
                    .is_empty()
                {
                    installed_names.insert(plan.name);
                }
            }
            let forward_roots: HashSet<String> = groups.keys().cloned().collect();
            let expansion = expand_rebuild_deps(
                &mut plans_to_build,
                &index,
                opts.rdeps,
                actual_rdeps_max,
                &installed_names,
                &config.build.stable_toolchain,
            )
            .await?;
            for (k, v) in &expansion.triggers {
                rebuild_triggers
                    .entry(k.clone())
                    .or_insert_with(|| v.clone());
                children_map.entry(v.clone()).or_default().push(k.clone());
            }
            for (k, v) in expansion.reasons {
                rebuild_reasons.entry(k.clone()).or_insert(v);
                if !groups.contains_key(&k) {
                    groups.insert(k.clone(), ResolutionGroup::Dependents);
                    let chain = rebuild_triggers
                        .get(&k)
                        .map(|trig| build_parent_chain(trig, &rebuild_triggers, &forward_roots))
                        .unwrap_or_default();
                    let direct = rebuild_triggers.get(&k).cloned().unwrap_or_default();
                    let trigger_inlined =
                        index.manifest_for(&direct).ok().flatten().is_some_and(|m| {
                            m.metadata.abi_stability == wright_plan::manifest::AbiStability::Inlined
                        });
                    let origin = if trigger_inlined || !matches!(v, RebuildReason::LinkDependency) {
                        CausalOrigin::InlinedInto(direct)
                    } else {
                        CausalOrigin::Links {
                            direct_upstream: direct,
                            trigger: chain.first().cloned(),
                        }
                    };
                    causal_origins.insert(k, origin);
                }
            }
        }
    }

    if !opts.include_targets {
        plans_to_build.retain(|p| !original_plans.contains(p));
    }

    // `plans_to_build` is a set; sort the member list so `ResolvedBuildSet`
    // is deterministic across runs (HashSet iteration is not).
    let mut names: Vec<String> = plans_to_build
        .iter()
        .map(|p| {
            PlanManifest::from_file(p)
                .map(|m| m.metadata.name)
                .context(format!("failed to parse plan file: {}", p.display()))
        })
        .collect::<Result<Vec<String>>>()?;
    names.sort();

    let retained_set: HashSet<String> = names.iter().cloned().collect();
    let mut visited = HashSet::new();
    let mut dfs_order = Vec::new();
    for root in &target_roots {
        visit_dfs(
            root,
            &children_map,
            &retained_set,
            &mut visited,
            &mut dfs_order,
        );
    }
    let mut remaining: Vec<String> = names
        .iter()
        .filter(|n| !visited.contains(*n))
        .cloned()
        .collect();
    remaining.sort();
    for rem in remaining {
        visit_dfs(
            &rem,
            &children_map,
            &retained_set,
            &mut visited,
            &mut dfs_order,
        );
    }

    Ok(ResolvedBuildSet {
        names,
        rebuild_reasons,
        rebuild_triggers,
        groups,
        causal_origins,
        dfs_order,
    })
}

pub fn create_execution_plan(
    config: &GlobalConfig,
    targets: Vec<String>,
    opts: &BuildPlanOptions,
    dep_domain: DepDomain,
) -> Result<BuildExecutionPlan> {
    let plan_dirs = plan_search_dirs(config);
    let index = wright_plan::discovery::PlanIndex::discover(&plan_dirs)?;
    let plans_to_build = resolve_targets(&targets, &index, &plan_dirs)?;

    if plans_to_build.is_empty() {
        return Err(WrightError::ForgeError(
            "No targets specified to build.".to_string(),
        ));
    }

    let reasons: HashMap<String, RebuildReason> = plans_to_build
        .iter()
        .filter_map(|p| PlanManifest::from_file(p).ok())
        .map(|m| (m.metadata.name, RebuildReason::Explicit))
        .collect();

    let mut graph = build_dep_map(
        &plans_to_build,
        opts.checksum,
        opts.mvp,
        reasons,
        &index,
        dep_domain,
    )?;

    if opts.is_build_op() && !opts.mvp {
        inject_bootstrap_passes(&mut graph)?;
    }

    let mut grouped_batches: Vec<Vec<String>> = Vec::new();
    for (name, batch) in construction_plan_batches(&graph.build_set, &graph.deps_map)? {
        if grouped_batches.len() <= batch {
            grouped_batches.resize_with(batch + 1, Vec::new);
        }
        grouped_batches[batch].push(name);
    }

    Ok(BuildExecutionPlan {
        name_to_path: graph.name_to_path,
        deps_map: graph.deps_map,
        build_set: graph.build_set,
        bootstrap_excluded: graph.bootstrap_excluded,
        rebuild_reasons: graph.rebuild_reasons,
        batches: grouped_batches,
    })
}

impl BuildExecutionPlan {
    pub fn batches(&self) -> &[Vec<String>] {
        &self.batches
    }

    pub fn plan_path_for_task(&self, task_name: &str) -> Option<&PathBuf> {
        self.name_to_path.get(task_name)
    }

    pub fn label_for_task(&self, task_name: &str, opts: &BuildPlanOptions) -> &'static str {
        construction_plan_label(task_name, &self.build_set, &self.rebuild_reasons, opts)
    }

    pub fn describe_task(&self, task_name: &str, opts: &BuildPlanOptions) -> String {
        describe_task_action(task_name, self.label_for_task(task_name, opts))
    }

    pub fn task_base_name(task: &str) -> &str {
        task.trim_end_matches(":bootstrap")
    }

    pub fn build_set(&self) -> &HashSet<String> {
        &self.build_set
    }

    pub fn deps_for_task(&self, task: &str) -> &[String] {
        self.deps_map.get(task).map(|v| v.as_slice()).unwrap_or(&[])
    }

    pub fn bootstrap_excluded_for(&self, task: &str) -> &[String] {
        self.bootstrap_excluded
            .get(task)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    pub fn is_post_bootstrap_full(&self, task: &str) -> bool {
        !task.ends_with(":bootstrap") && self.build_set.contains(&format!("{}:bootstrap", task))
    }
}

impl wright_scheduler::PackageGraphPlan for BuildExecutionPlan {
    fn build_set(&self) -> &HashSet<String> {
        &self.build_set
    }

    fn deps_for_task(&self, task: &str) -> &[String] {
        self.deps_for_task(task)
    }

    fn is_post_bootstrap_full(&self, task: &str) -> bool {
        self.is_post_bootstrap_full(task)
    }
}

impl BuildExecutionPlan {
    #[doc(hidden)]
    pub fn for_testing(
        build_set: HashSet<String>,
        deps_map: HashMap<String, Vec<String>>,
        name_to_path: HashMap<String, PathBuf>,
    ) -> Self {
        Self {
            name_to_path,
            deps_map,
            build_set,
            bootstrap_excluded: HashMap::new(),
            rebuild_reasons: HashMap::new(),
            batches: Vec::new(),
        }
    }
}

pub fn summarize_build_resources(config: &GlobalConfig) -> BuildResourceSummary {
    let available_cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let total_cpus = if let Some(cap) = config.build.max_cpus {
        available_cpus.min(cap.max(1))
    } else {
        available_cpus
    };

    BuildResourceSummary {
        total_cpus,
        concurrent_tasks: total_cpus,
    }
}

pub fn describe_build_resources(resources: BuildResourceSummary) -> String {
    let task_word = if resources.concurrent_tasks == 1 {
        "task"
    } else {
        "tasks"
    };
    let cpu_word = if resources.total_cpus == 1 {
        "cpu"
    } else {
        "cpus"
    };
    if resources.concurrent_tasks == resources.total_cpus {
        format!("{} {}", resources.total_cpus, cpu_word)
    } else {
        format!(
            "{} {}, {} {}",
            resources.concurrent_tasks, task_word, resources.total_cpus, cpu_word
        )
    }
}

pub fn describe_task_action(task_name: &str, label: &str) -> String {
    let plan_name = BuildExecutionPlan::task_base_name(task_name);
    match label {
        "build" => format!("forge {}", plan_name),
        "rebuild" => format!("rebuild {}", plan_name),
        "relink" => format!("relink {}", plan_name),
        "build:mvp" => format!("bootstrap {}", plan_name),
        "build:full" => format!("full rebuild {}", plan_name),
        _ => format!("process {}", plan_name),
    }
}

pub fn describe_batch_actions(
    plan: &BuildExecutionPlan,
    tasks: &[String],
    opts: &BuildPlanOptions,
) -> String {
    let mut actions = Vec::with_capacity(tasks.len());
    for task in tasks {
        actions.push(plan.describe_task(task, opts));
    }
    actions.join(", ")
}

/// Lint `targets` (every indexed plan when empty) and return how many plans
/// were linted. Fails when any error-level diagnostic is reported.
pub fn lint_dependency_graph_for_targets(
    config: &GlobalConfig,
    targets: &[String],
) -> Result<usize> {
    let plan_dirs = plan_search_dirs(config);
    let index = wright_plan::discovery::PlanIndex::discover(&plan_dirs)?;
    let plans_to_lint: HashSet<PathBuf> = if targets.is_empty() {
        index.catalog()?.paths().map(Path::to_path_buf).collect()
    } else {
        resolve_targets(targets, &index, &plan_dirs)?
    };

    let mut repository = wright_plan::lint_repository(&index)?;
    repository.extend(folio_diagnostics(&index)?);
    let mut errors = report_diagnostics("Repository Structure Report", &repository);
    errors += lint_static_plan_diagnostics(&index, &plans_to_lint)?;

    if plans_to_lint.is_empty() {
        return finish_lint(errors, 0);
    }

    // Cross-plan naming collisions and dependency-reference integrity
    // (docs/reference/plan-manifest.md promises these checks). Warnings are
    // advisory; a `plan:output` reference naming an output the plan does
    // not declare is an error.
    let mut ref_warnings = Vec::new();
    let mut ref_errors = Vec::new();
    for path in &plans_to_lint {
        if let Ok(manifest) = wright_plan::PlanManifest::from_file(path) {
            dep_reference_diagnostics(
                &manifest.metadata.name,
                &manifest,
                &index,
                &mut ref_warnings,
                &mut ref_errors,
            )?;
        }
    }
    let mut warnings = namespace_collision_warnings(&index);
    warnings.extend(ref_warnings);
    warnings.sort();
    warnings.dedup();
    for warning in &warnings {
        crate::outln!("  [warning] {}", warning);
    }
    ref_errors.sort();
    ref_errors.dedup();
    for error in &ref_errors {
        crate::outln!("  [error] {}", error);
    }
    errors += ref_errors.len();
    if errors > 0 {
        return finish_lint(errors, plans_to_lint.len());
    }

    let graph = graph::build_dep_map(
        &plans_to_lint,
        false,
        false,
        HashMap::new(),
        &index,
        DepDomain::ALL,
    )?;

    lint_dependency_graph(&graph)?;
    Ok(plans_to_lint.len())
}

/// L011: every active folio must parse, declare its own file name, and list
/// only plans in the index (ADR-0067).
fn folio_diagnostics(
    index: &wright_plan::discovery::PlanIndex,
) -> Result<Vec<wright_plan::LintDiagnostic>> {
    use wright_plan::{LintDiagnostic, LintLevel};
    let error = |message: String, help: &str| LintDiagnostic {
        code: "L011",
        level: LintLevel::Error,
        message,
        help: Some(help.to_string()),
    };

    let mut diagnostics = Vec::new();
    for folio in index.catalog()?.folios() {
        let manifest = match wright_part::folio::FolioManifest::load(&folio.path) {
            Ok(manifest) => manifest,
            Err(e) => {
                diagnostics.push(error(
                    format!("folio '@{}': {e}", folio.name),
                    "fix the folio manifest",
                ));
                continue;
            }
        };
        if manifest.folio.name != folio.name {
            diagnostics.push(error(
                format!(
                    "folio {} declares name '{}'",
                    folio.path.display(),
                    manifest.folio.name
                ),
                &format!("set `name = \"{}\"` or rename the file", folio.name),
            ));
        }
        for plan in &manifest.folio.plans {
            if index.entry_for(plan)?.is_none() {
                diagnostics.push(error(
                    format!(
                        "folio '@{}' lists '{plan}', which is not a plan in the index",
                        folio.name
                    ),
                    "fix the plan name or add the plan to a plan root",
                ));
            }
        }
    }
    Ok(diagnostics)
}

fn finish_lint(errors: usize, linted: usize) -> Result<usize> {
    if errors > 0 {
        return Err(WrightError::ValidationError(format!(
            "lint found {errors} error(s)"
        )));
    }
    Ok(linted)
}

/// Print a titled block of diagnostics; returns the number of errors.
fn report_diagnostics(title: &str, diagnostics: &[wright_plan::LintDiagnostic]) -> usize {
    if diagnostics.is_empty() {
        return 0;
    }
    let mut sorted: Vec<_> = diagnostics.iter().collect();
    sorted.sort_by(|a, b| (a.level, a.code, &a.message).cmp(&(b.level, b.code, &b.message)));
    crate::outln!("\n{}", title);
    for diag in sorted {
        crate::outln!("  [{}] {}: {}", diag.code, diag.level, diag.message);
        if let Some(ref help) = diag.help {
            crate::outln!("    help  {}", help);
        }
    }
    diagnostics
        .iter()
        .filter(|d| d.level == wright_plan::LintLevel::Error)
        .count()
}

/// Output names declared by a manifest: the `[[output]]` names in
/// multi-output mode, or the plan name itself for single-output plans.
/// (Local copy of `operations::install::manifest_part_names`; kept here so
/// the resolve layer does not depend on the operations layer.)
fn manifest_output_names(manifest: &PlanManifest) -> Vec<String> {
    match manifest.outputs {
        Some(wright_plan::manifest::OutputConfig::Multi(ref parts)) => {
            parts.iter().map(|(n, _)| n.clone()).collect()
        }
        _ => vec![manifest.metadata.name.clone()],
    }
}

/// Check one plan's dependency references against the plan index.
///
/// - A reference to a plan missing from the index is a warning: it may be
///   satisfied by an external `[[provide]]` at deploy time, but a typo
///   looks exactly the same, so it is reported.
/// - A `plan:output` reference whose output the plan does not declare is
///   an error: unambiguously broken.
fn dep_reference_diagnostics(
    name: &str,
    manifest: &PlanManifest,
    index: &wright_plan::discovery::PlanIndex,
    warnings: &mut Vec<String>,
    errors: &mut Vec<String>,
) -> Result<()> {
    let dep_fields = [
        ("build_deps", &manifest.build_deps),
        ("link_deps", &manifest.link_deps),
        ("runtime_deps", &manifest.runtime_deps),
    ];

    for (field, deps) in dep_fields {
        for dep_raw in deps {
            let dep_name = version::parse_dependency(dep_raw)
                .unwrap_or_else(|_| (dep_raw.clone(), None))
                .0;
            let dep_ref = version::parse_dep_ref(&dep_name);
            let plan_name = dep_ref.plan();

            let Some(dep_entry) = index.resolve_dependency(&dep_ref)? else {
                warnings.push(format!(
                    "plan '{}' {}: referenced plan '{}' is not in the plan index \
                     (only acceptable if externally provided at deploy time)",
                    name, field, plan_name
                ));
                continue;
            };

            if let Some(output) = dep_ref.output() {
                let declares = wright_plan::PlanManifest::from_file(&dep_entry.path)
                    .map(|m| manifest_output_names(&m))
                    .unwrap_or_default();
                if !declares.is_empty() && !declares.iter().any(|n| n == output) {
                    errors.push(format!(
                        "plan '{}' {}: plan '{}' declares no output named '{}' (declares: {})",
                        name,
                        field,
                        plan_name,
                        output,
                        declares.join(", ")
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Warn about cross-plan name collisions in the index: an output shadowing
/// another plan's name, or one output name declared by several plans. Both
/// are tolerated at deploy time (the universal identifier disambiguates
/// user targets), but they are flagged so plan authors opt in deliberately.
fn namespace_collision_warnings(index: &wright_plan::discovery::PlanIndex) -> Vec<String> {
    let Ok(all_manifests) = index.load_all() else {
        return Vec::new();
    };

    let mut plan_names = std::collections::HashSet::new();
    let mut output_owners: HashMap<String, Vec<String>> = HashMap::new();
    for (plan_name, manifest) in &all_manifests {
        plan_names.insert(plan_name.clone());
        for output in manifest_output_names(manifest) {
            output_owners
                .entry(output)
                .or_default()
                .push(plan_name.clone());
        }
    }

    let mut warnings = Vec::new();
    for (output, mut owners) in output_owners {
        owners.sort();
        owners.dedup();
        if owners.len() > 1 {
            warnings.push(format!(
                "output name '{}' is declared by plans {}; deployed part names are globally \
                 unique, so these outputs can never coexist on one system",
                output,
                owners.join(", ")
            ));
        }
        if plan_names.contains(&output)
            && let Some(foreign) = owners.iter().find(|o| *o != &output)
        {
            warnings.push(format!(
                "output '{}' of plan '{}' shadows the plan named '{}'; bare references \
                 resolve to the plan — write '{}:{}' where the output is meant",
                output, foreign, output, foreign, output
            ));
        }
    }
    warnings
}

/// Per-plan diagnostics: style ([`wright_plan::lint_manifest`]) for every
/// target, plus placement and tier policy ([`wright_plan::lint_plan`]) for
/// targets that are the active indexed copy of their plan. Returns the
/// number of errors, counting plans that fail to parse.
fn lint_static_plan_diagnostics(
    index: &wright_plan::discovery::PlanIndex,
    plans: &HashSet<PathBuf>,
) -> Result<usize> {
    let mut sorted: Vec<&PathBuf> = plans.iter().collect();
    sorted.sort();
    let mut errors = 0;
    for path in sorted {
        let manifest = match wright_plan::PlanManifest::from_file(path) {
            Ok(manifest) => manifest,
            Err(e) => {
                crate::outln!("\nPlan Report: {}", path.display());
                crate::outln!("  [error] failed to parse: {}", e);
                errors += 1;
                continue;
            }
        };
        let diagnostics = match index.entry_for(&manifest.metadata.name)? {
            Some(entry) if same_file(&entry.path, path) => {
                wright_plan::lint_plan(index, &entry, &manifest)?
            }
            _ => wright_plan::lint_manifest(&manifest),
        };
        errors += report_diagnostics(&format!("Plan Report: {}", path.display()), &diagnostics);
    }
    Ok(errors)
}

fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

fn lint_dependency_graph(graph: &bootstrap::PlanGraph) -> Result<()> {
    use bootstrap::{cycle_candidates_for, find_cycles, format_cycle_path, pick_candidate};
    let cycles = find_cycles(&graph.deps_map);

    crate::outln!("Dependency Analysis Report");
    crate::outln!(
        "Status: {}",
        if cycles.is_empty() {
            "acyclic"
        } else {
            "cyclic"
        }
    );

    if cycles.is_empty() {
        return Ok(());
    }

    crate::outln!();
    crate::outln!("Cycles ({}):", cycles.len());
    for (idx, cycle) in cycles.iter().enumerate() {
        crate::outln!("{}: {}", idx + 1, format_cycle_path(cycle, &graph.deps_map));
    }

    crate::outln!();
    crate::outln!("MVP Candidates (deterministic pick = fewest excluded edges, then name):");
    crate::outln!("Cycle | Candidate | Excludes | Selected");
    crate::outln!("----- | --------- | -------- | --------");
    for (idx, cycle) in cycles.iter().enumerate() {
        let candidates = cycle_candidates_for(cycle, graph);
        if candidates.is_empty() {
            crate::outln!("{} | - | - | no candidates", idx + 1);
            continue;
        }
        let chosen = pick_candidate(candidates.clone());
        for cand in candidates {
            let selected = match &chosen {
                Some(c) if c.part == cand.part && c.excluded == cand.excluded => "yes",
                _ => "no",
            };
            crate::outln!(
                "{} | {} | {} | {}",
                idx + 1,
                cand.part,
                cand.excluded.join(", "),
                selected
            );
        }
    }

    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RebuildReason {
    Explicit,
    LinkDependency,
    Transitive,
}

use std::ops::BitOr;

impl BitOr for DepDomain {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_plan(plans_dir: &Path, name: &str, extra: &str) -> PathBuf {
        let plan_dir = plans_dir.join(name);
        std::fs::create_dir_all(&plan_dir).unwrap();
        let path = plan_dir.join("plan.toml");
        std::fs::write(
            &path,
            format!(
                "name = \"{name}\"\nversion = \"1.0.0\"\nrelease = 1\ndescription = \"d\"\nlicense = \"MIT\"\narch = \"x86_64\"\n{extra}"
            ),
        )
        .unwrap();
        path
    }

    fn lint_index(plans_dir: &Path) -> wright_plan::discovery::PlanIndex {
        wright_plan::discovery::PlanIndex::discover(&[plans_dir.to_path_buf()]).unwrap()
    }

    #[test]
    fn dep_reference_diagnostics_flags_missing_and_undeclared() {
        let temp = tempfile::tempdir().unwrap();
        let plans_dir = temp.path().join("plans");
        write_plan(
            &plans_dir,
            "a",
            "[[output]]\nname = \"x\"\ndescription = \"x\"\ninclude = [\"/usr/lib/**\"]\n",
        );
        let c_path = write_plan(&plans_dir, "c", "");
        // c: build dep on a missing plan (warning), link dep on an
        // undeclared output (error), runtime deps on a declared output and
        // a constrained in-index plan (both clean).
        std::fs::write(
            &c_path,
            "name = \"c\"\nversion = \"1.0.0\"\nrelease = 1\ndescription = \"d\"\nlicense = \"MIT\"\narch = \"x86_64\"\nbuild_deps = [\"nope\"]\nlink_deps = [\"a:y\"]\nruntime_deps = [\"a:x\", \"a >= 1.0\"]\n",
        )
        .unwrap();

        let index = lint_index(&plans_dir);
        let manifest = PlanManifest::from_file(&c_path).unwrap();
        let (mut warnings, mut errors) = (Vec::new(), Vec::new());
        dep_reference_diagnostics("c", &manifest, &index, &mut warnings, &mut errors).unwrap();

        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("nope"), "{:?}", warnings);
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("no output named 'y'"), "{:?}", errors);
    }

    #[test]
    fn namespace_collision_warnings_cover_shadowing_and_coexistence() {
        let temp = tempfile::tempdir().unwrap();
        let plans_dir = temp.path().join("plans");
        write_plan(
            &plans_dir,
            "a",
            "[[output]]\nname = \"x\"\ndescription = \"x\"\ninclude = [\"/usr/lib/**\"]\n",
        );
        write_plan(&plans_dir, "x", "");

        let warnings = namespace_collision_warnings(&lint_index(&plans_dir));
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("shadows the plan named 'x'")),
            "shadowing warning present: {:?}",
            warnings
        );
        assert!(
            warnings.iter().any(|w| w.contains("declared by plans")),
            "coexistence warning present: {:?}",
            warnings
        );
    }

    #[test]
    fn namespace_collision_warnings_ignore_coinciding_single_output() {
        let temp = tempfile::tempdir().unwrap();
        let plans_dir = temp.path().join("plans");
        write_plan(&plans_dir, "zlib", "");

        let warnings = namespace_collision_warnings(&lint_index(&plans_dir));
        assert!(
            warnings.is_empty(),
            "no warnings for the coincide case: {:?}",
            warnings
        );
    }

    #[test]
    fn folio_diagnostics_check_name_parse_and_plan_references() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        write_plan(&root, "glibc", "");
        let folios = root.join("folios");
        std::fs::create_dir_all(&folios).unwrap();
        std::fs::write(
            folios.join("base.toml"),
            "[folio]\nname = \"base\"\nversion = \"1\"\nplans = [\"glibc\", \"ghost\"]\n",
        )
        .unwrap();
        std::fs::write(
            folios.join("renamed.toml"),
            "[folio]\nname = \"other\"\nversion = \"1\"\nplans = [\"glibc\"]\n",
        )
        .unwrap();
        std::fs::write(folios.join("broken.toml"), "[folio]\nname = \"broken\"\n").unwrap();
        std::fs::write(
            folios.join("clean.toml"),
            "[folio]\nname = \"clean\"\nversion = \"1\"\nplans = [\"glibc\"]\n",
        )
        .unwrap();

        let diagnostics = folio_diagnostics(&lint_index(&root)).unwrap();
        let messages: Vec<_> = diagnostics.iter().map(|d| d.message.as_str()).collect();
        assert_eq!(diagnostics.len(), 3, "{messages:?}");
        assert!(diagnostics.iter().all(|d| d.code == "L011"));
        assert!(messages.iter().any(|m| m.contains("'@base' lists 'ghost'")));
        assert!(messages.iter().any(|m| m.contains("declares name 'other'")));
        assert!(messages.iter().any(|m| m.starts_with("folio '@broken'")));
    }
}
