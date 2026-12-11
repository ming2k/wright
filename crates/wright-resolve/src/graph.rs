use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use tracing::{debug, trace};

use crate::bootstrap::{PlanGraph, collect_phase_deps};
use crate::error::{ResolveError, Result};
use wright_model::pipeline::DepKind;
use wright_model::version;
use wright_plan::discovery::PlanIndex;
use wright_plan::manifest::{OutputConfig, PlanManifest};
#[cfg(test)]
use wright_registry::database::InstalledDb;
use wright_registry::database::{Origin, ReadOnlyDb};

use crate::{BuildPlanOptions, DepDomain, MatchPolicy, RebuildReason};

pub(super) async fn expand_missing_dependencies(
    plans_to_build: &mut HashSet<PathBuf>,
    index: &PlanIndex,
    db: &ReadOnlyDb,
    policies: &[MatchPolicy],
    domain: DepDomain,
    max_depth: usize,
    stable_toolchain: &[String],
    reasons: &mut HashMap<String, RebuildReason>,
    triggers: &mut HashMap<String, String>,
    parent_map: &mut HashMap<String, String>,
    parent_kinds: &mut HashMap<String, DepKind>,
    children_map: &mut HashMap<String, Vec<String>>,
) -> Result<usize> {
    let mut build_set: HashSet<String> = HashSet::new();
    let mut traversal_seen: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<(String, usize)> = VecDeque::new();
    let mut resolved_count: usize = 0;

    let mut initial_names: Vec<String> = plans_to_build
        .iter()
        .filter_map(|path| PlanManifest::from_file(path).ok().map(|m| m.metadata.name))
        .collect();
    initial_names.sort();
    for name in initial_names {
        build_set.insert(name.clone());
        traversal_seen.insert(name.clone());
        queue.push_back((name, 0));
    }

    while let Some((name, depth)) = queue.pop_front() {
        let manifest = match index.manifest_for(&name)? {
            Some(m) => m,
            None => continue,
        };

        // Order strongest domain first (link > runtime > build) so `parent_kinds`
        // records the strongest relation between the parent and each dependency.
        let mut deps_to_check: Vec<(String, DepKind)> = Vec::new();
        if domain.contains(DepDomain::LINK) {
            deps_to_check.extend(
                manifest
                    .link_deps
                    .iter()
                    .map(|d| (d.clone(), DepKind::Link)),
            );
        }
        if domain.contains(DepDomain::RUNTIME) {
            deps_to_check.extend(
                manifest
                    .runtime_deps
                    .iter()
                    .map(|d| (d.clone(), DepKind::Runtime)),
            );
        }
        if domain.contains(DepDomain::BUILD) {
            deps_to_check.extend(
                manifest
                    .build_deps
                    .iter()
                    .map(|d| (d.clone(), DepKind::Build)),
            );
        }

        for (dep, dep_kind) in &deps_to_check {
            let dep_name = version::parse_dependency(dep)
                .unwrap_or_else(|_| (dep.clone(), None))
                .0;
            let dep_ref = version::parse_dep_ref(&dep_name);
            let dep_plan_name = dep_ref.plan().to_string();
            let dep_depth = depth + 1;

            if dep_depth > max_depth {
                continue;
            }

            if traversal_seen.insert(dep_plan_name.clone()) {
                trace!(event = "graph.enqueued", plan_name = %dep_plan_name, depth = dep_depth, "Dependency enqueued");
                parent_map
                    .entry(dep_plan_name.clone())
                    .or_insert_with(|| name.clone());
                parent_kinds
                    .entry(dep_plan_name.clone())
                    .and_modify(|existing| *existing = existing.stronger(*dep_kind))
                    .or_insert(*dep_kind);
                children_map
                    .entry(name.clone())
                    .or_default()
                    .push(dep_plan_name.clone());
                queue.push_back((dep_plan_name.clone(), dep_depth));
            } else if parent_map
                .get(&dep_plan_name)
                .is_some_and(|p| p == &name)
            {
                parent_kinds
                    .entry(dep_plan_name.clone())
                    .and_modify(|existing| *existing = existing.stronger(*dep_kind))
                    .or_insert(*dep_kind);
            }

            if policies.contains(&MatchPolicy::All)
                && stable_toolchain.iter().any(|t| t == &dep_plan_name)
            {
                continue;
            }

            if !build_set.contains(&dep_plan_name)
                && let Some(label) = dependency_match_label(&dep_ref, index, db, policies).await?
                && let Some(plan_path) = index.path_for(&dep_plan_name)?
            {
                debug!(event = "graph.resolving", plan_name = %dep_plan_name, "Resolving dependency");
                debug!(event = "graph.added", plan_name = %dep_plan_name, reason = %label, "Dependency added to build set");
                resolved_count += 1;
                plans_to_build.insert(plan_path);
                build_set.insert(dep_plan_name.clone());
                parent_map
                    .entry(dep_plan_name.clone())
                    .or_insert_with(|| name.clone());
                parent_kinds
                    .entry(dep_plan_name.clone())
                    .and_modify(|existing| *existing = existing.stronger(*dep_kind))
                    .or_insert(*dep_kind);
                triggers
                    .entry(dep_plan_name.clone())
                    .or_insert_with(|| name.clone());
                reasons
                    .entry(dep_plan_name.clone())
                    .or_insert(RebuildReason::Transitive);
            }
        }

        if !policies.contains(&MatchPolicy::All) && domain.contains(DepDomain::BUILD) {
            for build_dep in &manifest.build_deps {
                let build_dep_name = version::parse_dependency(build_dep)
                    .unwrap_or_else(|_| (build_dep.clone(), None))
                    .0;
                let build_dep_plan_name =
                    version::parse_dep_ref(&build_dep_name).plan().to_string();
                let build_dep_depth = depth + 1;
                if build_dep_depth >= max_depth {
                    continue;
                }

                let mut runtime_queue = VecDeque::new();
                runtime_queue.push_back((build_dep_plan_name.clone(), build_dep_depth));
                let mut runtime_seen = HashSet::new();
                runtime_seen.insert(build_dep_plan_name.clone());

                while let Some((cur, cur_depth)) = runtime_queue.pop_front() {
                    let cur_manifest = match index.manifest_for(&cur)? {
                        Some(m) => m,
                        None => continue,
                    };

                    for rdep in &cur_manifest.runtime_deps {
                        let rdep_name = version::parse_dependency(rdep)
                            .unwrap_or_else(|_| (rdep.clone(), None))
                            .0;
                        let rdep_ref = version::parse_dep_ref(&rdep_name);
                        let rdep_plan_name = rdep_ref.plan().to_string();
                        if !runtime_seen.insert(rdep_plan_name.clone()) {
                            continue;
                        }

                        let rdep_depth = cur_depth + 1;
                        if rdep_depth > max_depth {
                            continue;
                        }

                        if traversal_seen.insert(rdep_plan_name.clone()) {
                            trace!(event = "graph.enqueued", plan_name = %rdep_plan_name, depth = rdep_depth, needed_by = %build_dep_plan_name, "Reverse dependency enqueued");
                            parent_map
                                .entry(rdep_plan_name.clone())
                                .or_insert_with(|| cur.clone());
                            parent_kinds
                                .entry(rdep_plan_name.clone())
                                .or_insert(DepKind::Runtime);
                            children_map
                                .entry(cur.clone())
                                .or_default()
                                .push(rdep_plan_name.clone());
                            queue.push_back((rdep_plan_name.clone(), rdep_depth));
                        }

                        if !build_set.contains(&rdep_plan_name)
                            && let Some(label) =
                                dependency_match_label(&rdep_ref, index, db, policies).await?
                            && let Some(rdep_plan_path) = index.path_for(&rdep_plan_name)?
                        {
                            debug!(event = "graph.resolving", plan_name = %rdep_plan_name, needed_by = %build_dep_plan_name, "Resolving dependency");
                            debug!(event = "graph.added", plan_name = %rdep_plan_name, reason = %label, needed_by = %build_dep_plan_name, "Dependency added to build set");
                            resolved_count += 1;
                            plans_to_build.insert(rdep_plan_path);
                            build_set.insert(rdep_plan_name.clone());
                            parent_map
                                .entry(rdep_plan_name.clone())
                                .or_insert_with(|| cur.clone());
                            parent_kinds
                                .entry(rdep_plan_name.clone())
                                .or_insert(DepKind::Runtime);
                            triggers
                                .entry(rdep_plan_name.clone())
                                .or_insert_with(|| build_dep_plan_name.clone());
                            reasons
                                .entry(rdep_plan_name.clone())
                                .or_insert(RebuildReason::Transitive);
                        }

                        runtime_queue.push_back((rdep_plan_name, rdep_depth));
                    }
                }
            }
        }
    }

    Ok(resolved_count)
}

/// How a dependency reference stands in the deployed state, resolved with
/// exact namespaces: a bare plan name is satisfied by any deployed output
/// *of that plan*; `plan:output` only by the named output belonging to that
/// plan (or an externally provided part of the same name).
#[derive(Clone, Copy)]
enum DepDeployment {
    Missing,
    Deployed { all_external: bool },
}

async fn dep_deployment(db: &ReadOnlyDb, dep_ref: &version::DepRef) -> Result<DepDeployment> {
    match dep_ref.output() {
        Some(output) => {
            let Some(part) = db.get_part_with_plan(output).await? else {
                return Ok(DepDeployment::Missing);
            };
            // An externally provided part satisfies any reference to its
            // name; a deployed part must belong to the referenced plan —
            // an output name shadowing another plan does not count.
            if part.origin != Origin::External && part.plan_name != dep_ref.plan() {
                return Ok(DepDeployment::Missing);
            }
            Ok(DepDeployment::Deployed {
                all_external: part.origin == Origin::External,
            })
        }
        None => {
            let Some(plan_id) = db.get_plan_id_by_name(dep_ref.plan()).await? else {
                return Ok(DepDeployment::Missing);
            };
            let parts = db.get_parts_by_plan_id(plan_id).await?;
            if parts.is_empty() {
                return Ok(DepDeployment::Missing);
            }
            Ok(DepDeployment::Deployed {
                all_external: parts.iter().all(|p| p.origin == Origin::External),
            })
        }
    }
}

/// Returns the match reason label when the dependency matches any policy, or `None` if it doesn't.
/// Combines the match check and label derivation into a single database round-trip.
async fn dependency_match_label(
    dep_ref: &version::DepRef,
    index: &PlanIndex,
    db: &ReadOnlyDb,
    policies: &[MatchPolicy],
) -> Result<Option<&'static str>> {
    let deployment = dep_deployment(db, dep_ref).await?;
    for policy in policies {
        let label = match policy {
            MatchPolicy::All => Some("--match=all"),
            MatchPolicy::Missing => match deployment {
                DepDeployment::Missing => Some("missing"),
                DepDeployment::Deployed { .. } => None,
            },
            MatchPolicy::Installed => match deployment {
                DepDeployment::Deployed { .. }
                    if !dependency_plan_differs(deployment, dep_ref, index, db).await? =>
                {
                    Some("installed")
                }
                _ => None,
            },
            MatchPolicy::Outdated => match deployment {
                DepDeployment::Missing => Some("missing"),
                DepDeployment::Deployed { .. }
                    if dependency_plan_differs(deployment, dep_ref, index, db).await? =>
                {
                    Some("outdated")
                }
                _ => None,
            },
        };
        if label.is_some() {
            return Ok(label);
        }
    }
    Ok(None)
}

pub(super) async fn dependency_matches_policy(
    dep_name: &str,
    index: &PlanIndex,
    db: &ReadOnlyDb,
    policies: &[MatchPolicy],
) -> Result<bool> {
    // Exact namespaces make the multi-output fallback unnecessary: a bare
    // plan name is satisfied by any deployed output of that plan.
    let dep_ref = version::parse_dep_ref(dep_name);
    Ok(dependency_match_label(&dep_ref, index, db, policies)
        .await?
        .is_some())
}

/// Whether the deployed record of the dependency's plan diverges from the
/// current plan manifest. The comparison is strictly between the plan named
/// by the reference and its own manifest — never the record of another plan
/// that happens to deploy a same-named output.
async fn dependency_plan_differs(
    deployment: DepDeployment,
    dep_ref: &version::DepRef,
    index: &PlanIndex,
    db: &ReadOnlyDb,
) -> Result<bool> {
    match deployment {
        DepDeployment::Missing => Ok(true),
        // Assumed parts are explicitly declared as externally provided.
        // They have no local build plan to compare against, so treat them as
        // up-to-date — wright should never auto-schedule rebuilds for them.
        DepDeployment::Deployed { all_external: true } => Ok(false),
        DepDeployment::Deployed { .. } => {
            let Some(manifest) = index.manifest_for(dep_ref.plan())? else {
                return Ok(false);
            };
            let Some(plan) = db.get_plan(dep_ref.plan()).await? else {
                return Ok(true);
            };
            let manifest_ver = manifest.metadata.version.as_deref().unwrap_or("");
            Ok(plan.epoch != manifest.metadata.epoch as i64
                || plan.version != manifest_ver
                || plan.release != manifest.metadata.release as i64)
        }
    }
}

pub(super) fn construction_plan_batches(
    build_set: &HashSet<String>,
    deps_map: &HashMap<String, Vec<String>>,
) -> Result<Vec<(String, usize)>> {
    let mut indegree: HashMap<String, usize> = build_set
        .iter()
        .map(|name| (name.clone(), 0usize))
        .collect();
    let mut dependents: HashMap<String, Vec<String>> = HashMap::new();

    for name in build_set {
        let deps = deps_map.get(name).map(Vec::as_slice).unwrap_or(&[]);
        for dep in deps {
            if !build_set.contains(dep) {
                continue;
            }
            *indegree.get_mut(name).expect("build node exists") += 1;
            dependents
                .entry(dep.clone())
                .or_default()
                .push(name.clone());
        }
    }

    let mut ready: Vec<String> = indegree
        .iter()
        .filter_map(|(name, degree)| (*degree == 0).then_some(name.clone()))
        .collect();
    ready.sort();

    let mut ordered = Vec::with_capacity(build_set.len());
    let mut batch = 0usize;

    while !ready.is_empty() {
        let current_batch = ready;
        ready = Vec::new();

        for name in &current_batch {
            ordered.push((name.clone(), batch));
        }

        for name in current_batch {
            if let Some(children) = dependents.get(&name) {
                let mut next_ready = Vec::new();
                for child in children {
                    let degree = indegree.get_mut(child).expect("dependent exists");
                    *degree -= 1;
                    if *degree == 0 {
                        next_ready.push(child.clone());
                    }
                }
                ready.extend(next_ready);
            }
        }

        ready.sort();
        ready.dedup();
        batch += 1;
    }

    if ordered.len() != build_set.len() {
        let ordered_set: HashSet<_> = ordered.iter().map(|(n, _)| n.clone()).collect();
        let mut cycle_nodes: Vec<_> = build_set
            .iter()
            .filter(|name| !ordered_set.contains(*name))
            .cloned()
            .collect();
        cycle_nodes.sort();
        return Err(ResolveError::Cycle(format!(
            "dependency cycle detected among: {}",
            cycle_nodes.join(", ")
        )));
    }

    Ok(ordered)
}

pub(super) fn construction_plan_label(
    name: &str,
    build_set: &HashSet<String>,
    rebuild_reasons: &HashMap<String, RebuildReason>,
    opts: &BuildPlanOptions,
) -> &'static str {
    let is_bootstrap_task = name.ends_with(":bootstrap");
    let is_full_after_bootstrap =
        !is_bootstrap_task && build_set.contains(&format!("{}:bootstrap", name));

    if is_bootstrap_task || opts.mvp {
        "build:mvp"
    } else if is_full_after_bootstrap {
        "build:full"
    } else {
        match rebuild_reasons.get(name) {
            Some(RebuildReason::LinkDependency) => "relink",
            Some(RebuildReason::Transitive) => "rebuild",
            Some(RebuildReason::Explicit) | None => "build",
        }
    }
}

/// Outcome of reverse-dependency expansion: why each plan is being rebuilt
/// and, for plans pulled in transitively, which rebuilt dependency triggered
/// their inclusion.
pub(super) struct RebuildExpansion {
    pub reasons: HashMap<String, RebuildReason>,
    pub triggers: HashMap<String, String>,
}

pub(super) async fn expand_rebuild_deps(
    plans_to_build: &mut HashSet<PathBuf>,
    index: &PlanIndex,
    mode: DepDomain,
    max_depth: usize,
    installed_names: &HashSet<String>,
    stable_toolchain: &[String],
) -> Result<RebuildExpansion> {
    let mut reasons = HashMap::new();
    let mut triggers = HashMap::new();

    let mut runtime_deps: HashMap<String, Vec<String>> = HashMap::new();
    let mut build_deps: HashMap<String, Vec<String>> = HashMap::new();
    let mut link_deps: HashMap<String, Vec<String>> = HashMap::new();
    let mut all_name_to_path: HashMap<String, PathBuf> = HashMap::new();

    // Eagerly load manifests for all known plans — this function genuinely
    // needs a full view of the dependency graph to compute transitive rebuilds.
    let all_manifests = index.load_all()?;
    for (plan_name, m) in all_manifests {
        let r_deps: Vec<String> = m
            .runtime_deps
            .iter()
            .map(|d| {
                let name = version::parse_dependency(d)
                    .unwrap_or_else(|_| (d.to_string(), None))
                    .0;
                version::parse_dep_ref(&name).plan().to_string()
            })
            .collect();
        let b_deps: Vec<String> = m
            .build_deps
            .iter()
            .map(|d| {
                let name = version::parse_dependency(d)
                    .unwrap_or_else(|_| (d.to_string(), None))
                    .0;
                version::parse_dep_ref(&name).plan().to_string()
            })
            .collect();
        let l_deps: Vec<String> = m
            .link_deps
            .iter()
            .map(|d| {
                let name = version::parse_dependency(d)
                    .unwrap_or_else(|_| (d.to_string(), None))
                    .0;
                version::parse_dep_ref(&name).plan().to_string()
            })
            .collect();

        if let Some(path) = index.path_for(&plan_name)? {
            runtime_deps.insert(plan_name.clone(), r_deps);
            build_deps.insert(plan_name.clone(), b_deps);
            link_deps.insert(plan_name.clone(), l_deps);
            all_name_to_path.insert(plan_name, path);
        }
    }

    let mut rebuild_set: HashSet<String> = HashSet::new();
    for path in plans_to_build.iter() {
        if let Ok(m) = PlanManifest::from_file(path) {
            let name = m.metadata.name.clone();
            rebuild_set.insert(name.clone());
            reasons.insert(name, RebuildReason::Explicit);
        }
    }

    let mut current_depth = 0;
    loop {
        if current_depth >= max_depth {
            break;
        }
        let mut wave: Vec<(String, PathBuf, RebuildReason, String)> = Vec::new();
        for (name, path) in &all_name_to_path {
            if rebuild_set.contains(name) || !installed_names.contains(name) {
                continue;
            }

            // Find the first already-rebuilt dependency that pulls this plan
            // in, per dependency domain. The trigger is recorded so callers
            // can explain to the user why the plan is being rebuilt.
            let link_trigger = if mode.contains(DepDomain::LINK) {
                link_deps
                    .get(name)
                    .and_then(|deps| deps.iter().find(|d| rebuild_set.contains(*d)))
            } else {
                None
            };
            let runtime_trigger = if mode.contains(DepDomain::RUNTIME) {
                runtime_deps
                    .get(name)
                    .and_then(|deps| deps.iter().find(|d| rebuild_set.contains(*d)))
            } else {
                None
            };
            let build_trigger = if mode.contains(DepDomain::BUILD) {
                build_deps
                    .get(name)
                    .and_then(|deps| deps.iter().find(|d| rebuild_set.contains(*d)))
            } else {
                None
            };

            let trigger = link_trigger.or(runtime_trigger).or(build_trigger);
            if let Some(trigger) = trigger {
                if !mode.contains(DepDomain::ALL) && stable_toolchain.iter().any(|t| t == name) {
                    continue;
                }

                let reason = if link_trigger.is_some() {
                    RebuildReason::LinkDependency
                } else {
                    RebuildReason::Transitive
                };
                wave.push((name.clone(), path.clone(), reason, trigger.clone()));
            }
        }
        if wave.is_empty() {
            break;
        }
        for (name, path, reason, trigger) in wave {
            rebuild_set.insert(name.clone());
            plans_to_build.insert(path);
            reasons.insert(name.clone(), reason);
            triggers.insert(name, trigger);
        }
        current_depth += 1;
    }

    Ok(RebuildExpansion { reasons, triggers })
}

pub(super) fn build_dep_map(
    plans_to_build: &HashSet<PathBuf>,
    checksum: bool,
    is_mvp: bool,
    rebuild_reasons: HashMap<String, RebuildReason>,
    index: &PlanIndex,
    dep_domain: DepDomain,
) -> Result<PlanGraph> {
    let mut name_to_path = HashMap::new();
    let mut deps_map = HashMap::new();
    let mut build_set = HashSet::new();
    let mut bootstrap_excluded = HashMap::new();

    // Maps an output or plan name back to its owning plan. Plan identities
    // always win: a bare dependency reference names a plan (DepRef docs), so
    // a plan named `x` outranks another plan's output named `x`. Contested
    // output names (two plans declaring the same output) resolve to the
    // lexicographically smallest plan name, deterministically.
    let mut part_to_plan = HashMap::new();
    let mut known_plans = HashSet::new();

    // Load manifests for the explicit build set first.
    let mut build_manifests = Vec::with_capacity(plans_to_build.len());
    let mut validation_errors = Vec::new();
    for path in plans_to_build {
        match PlanManifest::from_file(path) {
            Ok(manifest) => {
                let name = manifest.metadata.name.clone();
                name_to_path.insert(name.clone(), path.clone());
                build_set.insert(name.clone());
                known_plans.insert(name.clone());
                part_to_plan.insert(name.clone(), name.clone());
                build_manifests.push((name, manifest));
            }
            Err(e) => {
                validation_errors.push(format!("{}: {}", path.display(), e));
            }
        }
    }
    build_manifests.sort_by(|a, b| a.0.cmp(&b.0));

    // Register outputs in a second, name-ordered pass so contested output
    // names resolve deterministically (first plan wins; plan identities were
    // already inserted above and are never overwritten here).
    for (name, manifest) in &build_manifests {
        if let Some(OutputConfig::Multi(ref parts)) = manifest.outputs {
            for (sub_name, _) in parts {
                part_to_plan
                    .entry(sub_name.clone())
                    .or_insert_with(|| name.clone());
            }
        }
    }

    if !validation_errors.is_empty() {
        return Err(ResolveError::Message(format!(
            "plan validation failed with {} error(s):\n  {}",
            validation_errors.len(),
            validation_errors.join("\n  ")
        )));
    }

    // Build the dep map.  Only parse dependency plans that are actually
    // reachable, so a broken plan elsewhere in the tree cannot block a build.
    for (name, manifest) in &build_manifests {
        // Pre-load direct dependencies into part_to_plan so that
        // collect_phase_deps can resolve multi-output references.
        let mut all_deps = Vec::new();
        if dep_domain.contains(DepDomain::BUILD) {
            all_deps.extend(manifest.build_deps.iter());
        }
        if dep_domain.contains(DepDomain::RUNTIME) {
            all_deps.extend(manifest.runtime_deps.iter());
        }
        if dep_domain.contains(DepDomain::LINK) {
            all_deps.extend(manifest.link_deps.iter());
        }
        for dep_raw in &all_deps {
            let dep_name = version::parse_dependency(dep_raw)
                .unwrap_or_else(|_| (dep_raw.to_string(), None))
                .0;
            let dep_plan_name = version::parse_dep_ref(&dep_name).plan().to_string();
            // Key on plan identity, not map membership: an output of another
            // plan may already occupy this name in part_to_plan, and the
            // plan itself must still be registered.
            if !known_plans.contains(&dep_plan_name)
                && let Some(dep_path) = index.path_for(&dep_plan_name)?
                && let Ok(dep_manifest) = PlanManifest::from_file(&dep_path)
            {
                known_plans.insert(dep_plan_name.clone());
                part_to_plan.insert(dep_plan_name.clone(), dep_plan_name.clone());
                if let Some(OutputConfig::Multi(ref parts)) = dep_manifest.outputs {
                    for (sub_name, _) in parts {
                        part_to_plan
                            .entry(sub_name.clone())
                            .or_insert_with(|| dep_plan_name.clone());
                    }
                }
            }
        }

        let mut deps = Vec::new();
        if !checksum {
            deps = collect_phase_deps(manifest, &part_to_plan, is_mvp, Some(index), dep_domain);

            if is_mvp {
                let full_deps =
                    collect_phase_deps(manifest, &part_to_plan, false, Some(index), dep_domain);
                let mvp_deps =
                    collect_phase_deps(manifest, &part_to_plan, true, Some(index), dep_domain);
                let excluded: Vec<String> = full_deps
                    .into_iter()
                    .filter(|d| !mvp_deps.contains(d))
                    .collect();
                if !excluded.is_empty() {
                    bootstrap_excluded.insert(name.clone(), excluded);
                }
            }
        }
        deps_map.insert(name.clone(), deps);
    }

    Ok(PlanGraph {
        name_to_path,
        deps_map,
        build_set,
        rebuild_reasons,
        part_to_plan,
        bootstrap_excluded,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use wright_registry::database::{NewPart, NewPlan};

    async fn test_db() -> InstalledDb {
        InstalledDb::open_in_memory().await.unwrap()
    }

    async fn add_plan(db: &InstalledDb, name: &str, outputs: &[(&str, Origin)]) {
        let plan_id = db
            .insert_plan(NewPlan {
                name,
                version: "1.0.0",
                release: 1,
                ..Default::default()
            })
            .await
            .unwrap();
        for (output, origin) in outputs {
            db.insert_part(NewPart {
                name: output,
                plan_id,
                origin: *origin,
                ..Default::default()
            })
            .await
            .unwrap();
        }
    }

    #[tokio::test]
    async fn bare_dep_is_deployed_when_any_output_of_plan_is_deployed() {
        let db = test_db().await;
        add_plan(
            &db,
            "llvm",
            &[("clang", Origin::Manual), ("lld", Origin::Manual)],
        )
        .await;

        let dep_ref = version::parse_dep_ref("llvm");
        assert!(matches!(
            dep_deployment(&db, &dep_ref).await.unwrap(),
            DepDeployment::Deployed {
                all_external: false
            }
        ));
    }

    #[tokio::test]
    async fn bare_dep_ignores_shadowing_output_of_another_plan() {
        let db = test_db().await;
        // Plan `x` deploys output `y`; plan `a` deploys an output named `x`.
        add_plan(&db, "x", &[("y", Origin::Manual)]).await;
        add_plan(&db, "a", &[("x", Origin::Manual)]).await;

        // A bare dep on plan `x` is satisfied by plan `x`'s own output, not
        // by the shadowing part named `x`.
        let dep_ref = version::parse_dep_ref("x");
        assert!(matches!(
            dep_deployment(&db, &dep_ref).await.unwrap(),
            DepDeployment::Deployed { .. }
        ));

        // The shadowing output satisfies `a:x`, but not `x:x` — plan `x`
        // has no output named `x`.
        let dep_ref = version::parse_dep_ref("a:x");
        assert!(matches!(
            dep_deployment(&db, &dep_ref).await.unwrap(),
            DepDeployment::Deployed { .. }
        ));
        let dep_ref = version::parse_dep_ref("x:x");
        assert!(matches!(
            dep_deployment(&db, &dep_ref).await.unwrap(),
            DepDeployment::Missing
        ));
    }

    #[tokio::test]
    async fn shadowing_output_does_not_satisfy_qualified_dep_on_other_plan() {
        let db = test_db().await;
        add_plan(&db, "a", &[("x", Origin::Manual)]).await;

        let dep_ref = version::parse_dep_ref("b:x");
        assert!(matches!(
            dep_deployment(&db, &dep_ref).await.unwrap(),
            DepDeployment::Missing
        ));
    }

    #[tokio::test]
    async fn external_parts_satisfy_and_mark_all_external() {
        let db = test_db().await;
        add_plan(&db, "x", &[("x", Origin::External)]).await;

        let dep_ref = version::parse_dep_ref("x");
        assert!(matches!(
            dep_deployment(&db, &dep_ref).await.unwrap(),
            DepDeployment::Deployed { all_external: true }
        ));
        // An externally provided part satisfies a qualified reference to
        // its name regardless of the referenced plan.
        let dep_ref = version::parse_dep_ref("anything:x");
        assert!(matches!(
            dep_deployment(&db, &dep_ref).await.unwrap(),
            DepDeployment::Deployed { all_external: true }
        ));
    }

    #[tokio::test]
    async fn plan_row_without_outputs_is_missing() {
        let db = test_db().await;
        db.insert_plan(NewPlan {
            name: "empty",
            ..Default::default()
        })
        .await
        .unwrap();

        let dep_ref = version::parse_dep_ref("empty");
        assert!(matches!(
            dep_deployment(&db, &dep_ref).await.unwrap(),
            DepDeployment::Missing
        ));
    }

    #[tokio::test]
    async fn missing_policy_ignores_shadowing_output() {
        let db = test_db().await;
        // Only plan `a`'s output `x` is deployed; plan `x` is not deployed.
        add_plan(&db, "a", &[("x", Origin::Manual)]).await;
        let index_dir = tempfile::tempdir().unwrap();
        let index = PlanIndex::discover(&[index_dir.path().to_path_buf()]).unwrap();

        let dep_ref = version::parse_dep_ref("x");
        let label = dependency_match_label(&dep_ref, &index, &db, &[MatchPolicy::Missing])
            .await
            .unwrap();
        assert_eq!(label, Some("missing"));
    }

    fn write_plan(plans_dir: &std::path::Path, name: &str, outputs: &[&str]) -> PathBuf {
        let plan_dir = plans_dir.join(name);
        std::fs::create_dir_all(&plan_dir).unwrap();
        let outputs_toml: String = outputs
            .iter()
            .map(|o| {
                format!(
                    "\n[[output]]\nname = \"{o}\"\ndescription = \"{o} output\"\ninclude = [\"/usr/lib/**\"]\n"
                )
            })
            .collect();
        std::fs::write(
            plan_dir.join("plan.toml"),
            format!(
                "name = \"{name}\"\nversion = \"1.0.0\"\nrelease = 1\ndescription = \"{name} plan\"\nlicense = \"MIT\"\narch = \"x86_64\"\n{outputs_toml}"
            ),
        )
        .unwrap();
        plan_dir.join("plan.toml")
    }

    fn dep_map_for(plans_dir: &std::path::Path, paths: &[PathBuf]) -> HashMap<String, String> {
        let index = PlanIndex::discover(&[plans_dir.to_path_buf()]).unwrap();
        let plans_to_build: HashSet<PathBuf> = paths.iter().cloned().collect();
        build_dep_map(
            &plans_to_build,
            true,
            false,
            HashMap::new(),
            &index,
            DepDomain::ALL,
        )
        .unwrap()
        .part_to_plan
    }

    #[test]
    fn part_to_plan_prefers_plan_identity_over_shadowing_output() {
        let temp = tempfile::tempdir().unwrap();
        let plans_dir = temp.path().join("plans");
        // Plan `a` declares an output named `x`; plan `x` also exists.
        let a = write_plan(&plans_dir, "a", &["x"]);
        let x = write_plan(&plans_dir, "x", &[]);

        let part_to_plan = dep_map_for(&plans_dir, &[a, x]);
        assert_eq!(part_to_plan.get("x"), Some(&"x".to_string()));
    }

    #[test]
    fn part_to_plan_resolves_contested_outputs_deterministically() {
        let temp = tempfile::tempdir().unwrap();
        let plans_dir = temp.path().join("plans");
        // Two plans declare an output named `x`; the lexicographically
        // smallest plan name wins regardless of iteration order.
        let b = write_plan(&plans_dir, "b", &["x"]);
        let a = write_plan(&plans_dir, "a", &["x"]);

        let part_to_plan = dep_map_for(&plans_dir, &[b, a]);
        assert_eq!(part_to_plan.get("x"), Some(&"a".to_string()));
    }

    #[test]
    fn part_to_plan_preload_registers_shadowed_plan_identity() {
        let temp = tempfile::tempdir().unwrap();
        let plans_dir = temp.path().join("plans");
        // Build-set plan `a` claims output name `x` in the map; plan `c`
        // depends on plan `x`, whose identity must still be registered.
        let a = write_plan(&plans_dir, "a", &["x"]);
        let c = write_plan(&plans_dir, "c", &[]);
        std::fs::write(
            &c,
            "name = \"c\"\nversion = \"1.0.0\"\nrelease = 1\ndescription = \"c plan\"\nlicense = \"MIT\"\narch = \"x86_64\"\nbuild_deps = [\"x\"]\n",
        )
        .unwrap();
        write_plan(&plans_dir, "x", &[]);

        let part_to_plan = dep_map_for(&plans_dir, &[a, c]);
        assert_eq!(part_to_plan.get("x"), Some(&"x".to_string()));
    }
}
