use std::collections::HashSet;
use std::path::Path;

use crate::config::GlobalConfig;
use crate::error::{Diagnostic, Result, WrightError};
use crate::operations::install::{InstallRequest, execute_install, manifest_part_names};
use crate::resolve::{
    DepDomain, MatchPolicy, RebuildReason, ResolveOptions, plan_search_dirs, resolve_build_set,
};
use wright_part::store::LocalPartStore;
use wright_plan::discovery::PlanIndex;
use wright_plan::manifest::PlanManifest;
use wright_registry::database::{InstalledDb, PlanRecord, ReadOnlyDb};

use super::cache_purge;

#[allow(clippy::too_many_arguments)]
pub async fn execute_upgrade(
    targets: Vec<String>,
    force: bool,
    fresh: bool,
    no_cache: bool,
    dry_run: bool,
    assume_yes: bool,
    rdeps: DepDomain,
    deps_depth: Option<usize>,
    rdeps_depth: Option<usize>,
    no_inhibit_rebuild: bool,
    config: &GlobalConfig,
    db_path: &Path,
    root_dir: &Path,
    verbose: u8,
    quiet: bool,
    part_store: &LocalPartStore,
) -> Result<()> {
    let mut targets = targets;

    // Handle `all` — find every installed plan that has a newer version
    // available. With `--no-cache`, `all` means every installed plan: a cold
    // build must not be filtered down to "already outdated" (ADR-0057).
    if targets.iter().any(|t| t == "all") {
        targets = if no_cache {
            all_installed_plans(config, db_path).await?
        } else {
            find_outdated_plans(config, db_path).await?
        };
        if targets.is_empty() {
            if !quiet {
                if no_cache {
                    crate::cli_output!("no installed plans to rebuild");
                } else {
                    crate::cli_output!("all plans are up to date");
                }
            }
            return Ok(());
        }
        if !quiet {
            crate::cli_output!("found {} plan(s) to upgrade", targets.len());
        }
    } else {
        // For explicit targets: validate that targets exist and are installed.
        if force || no_cache {
            validate_upgrade_targets(&targets, config, db_path).await?;
        } else {
            targets = filter_outdated_targets(&targets, config, db_path).await?;
            if targets.is_empty() {
                if !quiet {
                    crate::cli_output!("specified plans are already up to date");
                }
                return Ok(());
            }
        }
    }

    if targets.is_empty() {
        return Err(WrightError::ForgeError(
            "no targets specified (pass plan names or `all`)".into(),
        ));
    }

    // Resolve build set including link reverse-dependencies.
    // preserve_targets=true so the outdated explicit targets are always rebuilt.
    // If deps_depth is Some, user explicitly requested forward dependency traversal/upgrade.
    let dep_match_policies = if deps_depth.is_some() {
        if force {
            vec![MatchPolicy::All]
        } else {
            vec![MatchPolicy::Outdated]
        }
    } else {
        vec![MatchPolicy::Missing]
    };

    let resolve_opts = ResolveOptions {
        deps: DepDomain::ALL,
        rdeps,
        match_policies: vec![MatchPolicy::Outdated],
        dep_match_policies: Some(dep_match_policies),
        deps_depth,
        rdeps_depth,
        include_targets: true,
        preserve_targets: true,
    };

    let build_set = resolve_build_set(config, db_path, targets.clone(), resolve_opts)
        .await
        .map_err(|e| WrightError::context("resolve upgrade set", e))?;

    if build_set.names.is_empty() {
        if !quiet {
            crate::cli_output!("nothing to upgrade");
        }
        return Ok(());
    }

    let target_set: HashSet<&str> = targets.iter().map(String::as_str).collect();
    let describe_extra = |name: &str| {
        describe_rdep(
            name,
            build_set.rebuild_reasons.get(name),
            build_set.rebuild_triggers.get(name),
        )
    };

    if dry_run {
        if no_cache {
            let keep = cache_purge::keep_entries_for_names(config, &build_set.names)?;
            let purge = cache_purge::plan(config, db_path, &keep, &config.general.parts_dir)?;
            crate::cli_action!("Dry-run", "would purge {}", cache_purge::summary(&purge));
        }
        crate::cli_output!("[dry-run] upgrade -> {}", root_dir.display());
        crate::cli_output!(
            "[dry-run] would rebuild and deploy {} plan(s):",
            build_set.names.len()
        );
        for name in &build_set.names {
            if target_set.contains(name.as_str()) {
                crate::cli_output!("  {}", name);
            } else {
                crate::cli_output!("  {}", describe_extra(name));
            }
        }
        return Ok(());
    }

    // Run the full install workflow (resolve → forge → seal → deploy) for the resolved set.
    execute_install(InstallRequest {
        targets: build_set.names.clone(),
        deps: DepDomain::ALL,
        rdeps: DepDomain::empty(),
        match_policies: vec![],
        dep_match_policies: None,
        deps_depth: None,
        rdeps_depth: None,
        force,
        clean: force || fresh || no_cache,
        no_cache,
        config,
        db_path,
        root_dir,
        verbose,
        quiet,
        part_store,
        build_opts: None,
        run_hooks: true,
        dry_run: false,
        assume_yes,
        resolved_build_set: Some(build_set),
        inhibit_rebuild: !no_inhibit_rebuild && config.build.inhibit_abi_rebuild && !no_cache,
        reject_outdated_targets: false,
    })
    .await
}

/// Render a reverse dependency pulled into an upgrade together with the
/// reason it is being rebuilt, e.g. `aegis (link-depends on optics)` or
/// `wavora (depends on aegis)`. Falls back to the bare plan name when no
/// trigger was recorded.
fn describe_rdep(name: &str, reason: Option<&RebuildReason>, trigger: Option<&String>) -> String {
    let Some(trigger) = trigger else {
        return name.to_string();
    };
    match reason {
        Some(RebuildReason::LinkDependency) => format!("{name} (link-depends on {trigger})"),
        _ => format!("{name} (depends on {trigger})"),
    }
}

/// Decide whether an installed plan is outdated relative to its current plan
/// manifest, taking the manifest as the source of truth. A plan is outdated
/// when the deployed (epoch, version, release) differs, when the manifest
/// content changed since deploy (the recorded checksum covers added/removed
/// outputs, include-pattern edits, dependency changes, etc.), or — for plans
/// deployed before provenance was recorded, which have no checksum — when
/// the declared outputs no longer match the parts registered for the plan.
pub(crate) async fn plan_is_outdated(
    db: &ReadOnlyDb,
    manifest: &PlanManifest,
    plan: &PlanRecord,
) -> Result<bool> {
    let triple_changed = plan.epoch != manifest.metadata.epoch as i64
        || plan.release != manifest.metadata.release as i64
        || plan.version != manifest.metadata.version.as_deref().unwrap_or("");
    if triple_changed {
        return Ok(true);
    }

    if let (Some(deployed), Some(current)) = (&plan.plan_checksum, &manifest.plan_checksum) {
        if deployed != current {
            return Ok(true);
        }

        // `plan.toml` is byte-identical, but a plan is more than its plan.toml:
        // `[[sources]] type = "local"` files live beside it and are build inputs
        // (ADR-0055). Without this check the plan reports "already up to date"
        // while its installed parts still carry the previous file's bytes.
        if let Some(recorded) = &plan.source_checksums
            && let Ok(current_sources) = super::plan_drift::current_source_provenance(manifest)
            && super::plan_drift::source_provenance_drifted(recorded, &current_sources)
                == Some(true)
        {
            return Ok(true);
        }

        return Ok(false);
    }

    // Legacy deployments carry no plan checksum: fall back to comparing the
    // manifest's declared outputs against the registered parts.
    let expected: HashSet<String> = manifest_part_names(manifest).into_iter().collect();
    let installed: HashSet<String> = db
        .get_parts_by_plan(&plan.name)
        .await?
        .into_iter()
        .map(|p| p.name)
        .collect();
    Ok(expected != installed)
}

async fn validate_upgrade_targets(
    targets: &[String],
    config: &GlobalConfig,
    db_path: &Path,
) -> Result<()> {
    let db = InstalledDb::open(db_path, Some(&crate::ledger::dir(config, Some(db_path))))
        .await
        .map_err(|e| WrightError::context("open database", e))?;

    let plan_dirs = plan_search_dirs(config);
    let index = PlanIndex::discover(&plan_dirs)?;

    for target in targets {
        let plan_path = match index.path_for(target)? {
            Some(p) => p,
            None => {
                return Err(WrightError::ValidationError(format!(
                    "Target not found: {target}"
                )));
            }
        };

        let manifest = match PlanManifest::from_file(&plan_path) {
            Ok(m) => m,
            Err(e) => {
                return Err(WrightError::context(
                    format!("failed to parse plan {target}"),
                    e,
                ));
            }
        };

        if db.get_plan(&manifest.metadata.name).await?.is_none() {
            return Err(WrightError::diagnostic(
                Diagnostic::new(format!("plan '{target}' is not installed"))
                    .help(format!("run `wright install {target}` to deploy it")),
            ));
        }
    }

    Ok(())
}

/// Filter explicit targets to only those whose plan manifest differs from the
/// deployed version.
async fn filter_outdated_targets(
    targets: &[String],
    config: &GlobalConfig,
    db_path: &Path,
) -> Result<Vec<String>> {
    let db = InstalledDb::open(db_path, Some(&crate::ledger::dir(config, Some(db_path))))
        .await
        .map_err(|e| WrightError::context("open database", e))?;

    let plan_dirs = plan_search_dirs(config);
    let index = PlanIndex::discover(&plan_dirs)?;

    let mut outdated = Vec::new();
    for target in targets {
        let plan_path = match index.path_for(target)? {
            Some(p) => p,
            None => {
                return Err(WrightError::ValidationError(format!(
                    "Target not found: {target}"
                )));
            }
        };

        let manifest = match PlanManifest::from_file(&plan_path) {
            Ok(m) => m,
            Err(_) => continue,
        };

        // Look up the registered plan record (not a part). For multi-output
        // plans the output parts are named after their `[[output]]` entries
        // (e.g. `gcc-libs`, `gcc-dev`) and need not include the plan name
        // itself, so a part lookup keyed on the plan name would miss them and
        // wrongly report the target as not installed. The `plans` table is
        // keyed by plan name and tracks the deployed version regardless of how
        // many outputs the plan produces.
        let plan = match db.get_plan(&manifest.metadata.name).await? {
            Some(p) => p,
            None => {
                return Err(WrightError::diagnostic(
                    Diagnostic::new(format!("plan '{target}' is not installed"))
                        .help(format!("run `wright install {target}` to deploy it")),
                ));
            }
        };

        if plan_is_outdated(&db, &manifest, &plan).await? {
            outdated.push(target.clone());
        }
    }

    Ok(outdated)
}

/// Every installed plan that still has a local `plan.toml`.
///
/// A cold `upgrade all` is not filtered by staleness: "all" means all of them
/// (ADR-0057). Installed plans whose local manifest has disappeared are skipped
/// — there is nothing to rebuild them from.
async fn all_installed_plans(config: &GlobalConfig, db_path: &Path) -> Result<Vec<String>> {
    let db = InstalledDb::open(db_path, Some(&crate::ledger::dir(config, Some(db_path))))
        .await
        .map_err(|e| WrightError::context("open database", e))?;

    let plans = db
        .list_plans()
        .await
        .map_err(|e| WrightError::context("list plans", e))?;

    let plan_dirs = plan_search_dirs(config);
    let index = PlanIndex::discover(&plan_dirs)?;

    let mut names = Vec::new();
    for plan in plans {
        if index.path_for(&plan.name)?.is_some() {
            names.push(plan.name);
        } else {
            tracing::warn!(
                event = "upgrade.no_local_plan",
                plan_name = %plan.name,
                "Skipping installed plan with no local plan.toml in a cold upgrade"
            );
        }
    }
    Ok(names)
}

/// Scan every installed plan, compare the deployed record with the current
/// plan manifest, and return the names of plans that are outdated.
async fn find_outdated_plans(config: &GlobalConfig, db_path: &Path) -> Result<Vec<String>> {
    let db = InstalledDb::open(db_path, Some(&crate::ledger::dir(config, Some(db_path))))
        .await
        .map_err(|e| WrightError::context("open database", e))?;

    let plans = db
        .list_plans()
        .await
        .map_err(|e| WrightError::context("list plans", e))?;

    let plan_dirs = plan_search_dirs(config);
    let index = PlanIndex::discover(&plan_dirs)?;

    let mut outdated = Vec::new();
    for plan in plans {
        let Some(plan_path) = index.path_for(&plan.name)? else {
            continue; // no local plan for this installed plan
        };

        let manifest = match PlanManifest::from_file(&plan_path) {
            Ok(m) => m,
            Err(_) => continue,
        };

        if plan_is_outdated(&db, &manifest, &plan).await? {
            outdated.push(plan.name.clone());
        }
    }
    Ok(outdated)
}

#[cfg(test)]
mod tests {
    use super::{describe_rdep, filter_outdated_targets};
    use crate::config::GlobalConfig;
    use crate::resolve::RebuildReason;
    use wright_registry::database::{InstalledDb, NewPart, NewPlan};

    #[test]
    fn describe_rdep_explains_link_and_transitive_triggers() {
        let trigger = "optics".to_string();
        assert_eq!(
            describe_rdep(
                "aegis",
                Some(&RebuildReason::LinkDependency),
                Some(&trigger)
            ),
            "aegis (link-depends on optics)"
        );
        assert_eq!(
            describe_rdep("wavora", Some(&RebuildReason::Transitive), Some(&trigger)),
            "wavora (depends on optics)"
        );
        // No recorded trigger (e.g. pulled in for another reason): bare name.
        assert_eq!(describe_rdep("orphan", None, None), "orphan");
    }

    #[tokio::test]
    async fn explicit_multi_output_plan_is_detected_as_outdated() {
        let temp = tempfile::tempdir().unwrap();
        let plans_dir = temp.path().join("plans");
        let plan_dir = plans_dir.join("split-plan");
        std::fs::create_dir_all(&plan_dir).unwrap();
        std::fs::write(
            plan_dir.join("plan.toml"),
            r#"
name = "split-plan"
version = "2.0.0"
release = 1
description = "split plan"
license = "MIT"
arch = "x86_64"

[[output]]
name = "split-runtime"
description = "runtime output"
include = ["/usr/lib/**"]

[[output]]
name = "split-devel"
description = "development output"
include = ["/usr/include/**"]
"#,
        )
        .unwrap();

        let db_path = temp.path().join("wright.db");
        let db = InstalledDb::open(&db_path, None).await.unwrap();
        let plan_id = db
            .insert_plan(NewPlan {
                name: "split-plan",
                version: "1.0.0",
                release: 1,
                epoch: 0,
                arch: "x86_64",
            })
            .await
            .unwrap();
        for output in ["split-runtime", "split-devel"] {
            db.insert_part(NewPart {
                name: output,
                plan_id,
                ..Default::default()
            })
            .await
            .unwrap();
        }
        assert!(db.get_part("split-plan").await.unwrap().is_none());
        drop(db);

        let mut config = GlobalConfig::default();
        config.general.plans_dir = plans_dir;

        let outdated = filter_outdated_targets(&["split-plan".to_string()], &config, &db_path)
            .await
            .unwrap();
        assert_eq!(outdated, ["split-plan"]);
    }

    #[tokio::test]
    async fn uninstalled_plan_target_fails_with_clear_error() {
        let temp = tempfile::tempdir().unwrap();
        let plans_dir = temp.path().join("plans");
        let plan_dir = plans_dir.join("my-app");
        std::fs::create_dir_all(&plan_dir).unwrap();
        std::fs::write(
            plan_dir.join("plan.toml"),
            r#"
name = "my-app"
version = "1.0.0"
release = 1
description = "app"
license = "MIT"
arch = "x86_64"
"#,
        )
        .unwrap();

        let db_path = temp.path().join("wright.db");
        let db = InstalledDb::open(&db_path, None).await.unwrap();
        drop(db);

        let mut config = GlobalConfig::default();
        config.general.plans_dir = plans_dir;

        let err = filter_outdated_targets(&["my-app".to_string()], &config, &db_path)
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("is not installed"),
            "expected 'is not installed', got: {err}"
        );
    }

    /// Same manifest version as deployed, but the plan gained an output and
    /// the deployment predates provenance recording (no plan checksum): the
    /// output-set fallback must flag the plan as outdated.
    #[tokio::test]
    async fn added_output_without_version_bump_is_detected_as_outdated() {
        let temp = tempfile::tempdir().unwrap();
        let plans_dir = temp.path().join("plans");
        let plan_dir = plans_dir.join("split-plan");
        std::fs::create_dir_all(&plan_dir).unwrap();
        std::fs::write(
            plan_dir.join("plan.toml"),
            r#"
name = "split-plan"
version = "1.0.0"
release = 1
description = "split plan"
license = "MIT"
arch = "x86_64"

[[output]]
name = "split-runtime"
description = "runtime output"
include = ["/usr/lib/**"]

[[output]]
name = "split-devel"
description = "development output"
include = ["/usr/include/**"]
"#,
        )
        .unwrap();

        let db_path = temp.path().join("wright.db");
        let db = InstalledDb::open(&db_path, None).await.unwrap();
        let plan_id = db
            .insert_plan(NewPlan {
                name: "split-plan",
                version: "1.0.0",
                release: 1,
                epoch: 0,
                arch: "x86_64",
            })
            .await
            .unwrap();
        // Only the runtime output is deployed; split-devel was added later.
        db.insert_part(NewPart {
            name: "split-runtime",
            plan_id,
            ..Default::default()
        })
        .await
        .unwrap();
        drop(db);

        let mut config = GlobalConfig::default();
        config.general.plans_dir = plans_dir;

        let outdated = filter_outdated_targets(&["split-plan".to_string()], &config, &db_path)
            .await
            .unwrap();
        assert_eq!(outdated, ["split-plan"]);
    }

    /// Same version triple, but the recorded plan checksum no longer matches
    /// the manifest on disk (e.g. an output was added): outdated.
    #[tokio::test]
    async fn changed_plan_checksum_is_detected_as_outdated() {
        let temp = tempfile::tempdir().unwrap();
        let plans_dir = temp.path().join("plans");
        let plan_dir = plans_dir.join("solo");
        std::fs::create_dir_all(&plan_dir).unwrap();
        std::fs::write(
            plan_dir.join("plan.toml"),
            r#"
name = "solo"
version = "1.0.0"
release = 1
description = "solo plan"
license = "MIT"
arch = "x86_64"
"#,
        )
        .unwrap();

        let db_path = temp.path().join("wright.db");
        let db = InstalledDb::open(&db_path, None).await.unwrap();
        let plan_id = db
            .insert_plan(NewPlan {
                name: "solo",
                version: "1.0.0",
                release: 1,
                epoch: 0,
                arch: "x86_64",
            })
            .await
            .unwrap();
        db.insert_part(NewPart {
            name: "solo",
            plan_id,
            ..Default::default()
        })
        .await
        .unwrap();
        db.set_plan_provenance(
            plan_id,
            wright_registry::database::NewPlanProvenance {
                plan_checksum: Some(
                    "0000000000000000000000000000000000000000000000000000000000000000",
                ),
                source_checksums: &[],
                wright_version: "test",
                isolation: "none",
            },
        )
        .await
        .unwrap();
        drop(db);

        let mut config = GlobalConfig::default();
        config.general.plans_dir = plans_dir;

        let outdated = filter_outdated_targets(&["solo".to_string()], &config, &db_path)
            .await
            .unwrap();
        assert_eq!(outdated, ["solo"]);
    }

    /// ADR-0055: `plan.toml` is byte-identical, but a `[[sources]] type =
    /// "local"` file bundled with the plan changed. The plan is drift and must
    /// be selected, or `wright upgrade` would report "already up to date" and
    /// ship the previous bytes.
    #[tokio::test]
    async fn edited_local_source_is_detected_as_outdated() {
        let temp = tempfile::tempdir().unwrap();
        let plans_dir = temp.path().join("plans");
        let plan_dir = plans_dir.join("solo");
        std::fs::create_dir_all(&plan_dir).unwrap();
        let plan_path = plan_dir.join("plan.toml");
        std::fs::write(
            &plan_path,
            r#"
name = "solo"
version = "1.0.0"
release = 1
description = "solo plan"
license = "MIT"
arch = "x86_64"

[[sources]]
type = "local"
path = "solo.service"
"#,
        )
        .unwrap();
        std::fs::write(plan_dir.join("solo.service"), "ExecStart=/bin/old\n").unwrap();

        let manifest = wright_plan::manifest::PlanManifest::from_file(&plan_path).unwrap();
        let checksum = manifest.plan_checksum.clone().unwrap();
        // What the sealed parts recorded: the original file's content address.
        let recorded = crate::operations::plan_drift::current_source_provenance(&manifest).unwrap();

        let db_path = temp.path().join("wright.db");
        let db = InstalledDb::open(&db_path, None).await.unwrap();
        let plan_id = db
            .insert_plan(NewPlan {
                name: "solo",
                version: "1.0.0",
                release: 1,
                epoch: 0,
                arch: "x86_64",
            })
            .await
            .unwrap();
        db.insert_part(NewPart {
            name: "solo",
            plan_id,
            ..Default::default()
        })
        .await
        .unwrap();
        db.set_plan_provenance(
            plan_id,
            wright_registry::database::NewPlanProvenance {
                plan_checksum: Some(&checksum),
                source_checksums: &recorded,
                wright_version: "test",
                isolation: "none",
            },
        )
        .await
        .unwrap();
        drop(db);

        let mut config = GlobalConfig::default();
        config.general.plans_dir = plans_dir;

        // plan.toml untouched, source untouched: up to date.
        let outdated = filter_outdated_targets(&["solo".to_string()], &config, &db_path)
            .await
            .unwrap();
        assert!(outdated.is_empty(), "expected up to date, got {outdated:?}");

        // Only the bundled file's bytes move.
        std::fs::write(plan_dir.join("solo.service"), "ExecStart=/bin/new\n").unwrap();
        let outdated = filter_outdated_targets(&["solo".to_string()], &config, &db_path)
            .await
            .unwrap();
        assert_eq!(outdated, ["solo"]);
    }

    /// Same version triple and a matching plan checksum: up to date.
    #[tokio::test]
    async fn matching_plan_checksum_is_up_to_date() {
        let temp = tempfile::tempdir().unwrap();
        let plans_dir = temp.path().join("plans");
        let plan_dir = plans_dir.join("solo");
        std::fs::create_dir_all(&plan_dir).unwrap();
        let plan_path = plan_dir.join("plan.toml");
        std::fs::write(
            &plan_path,
            r#"
name = "solo"
version = "1.0.0"
release = 1
description = "solo plan"
license = "MIT"
arch = "x86_64"
"#,
        )
        .unwrap();
        let checksum = wright_plan::manifest::PlanManifest::from_file(&plan_path)
            .unwrap()
            .plan_checksum
            .unwrap();

        let db_path = temp.path().join("wright.db");
        let db = InstalledDb::open(&db_path, None).await.unwrap();
        let plan_id = db
            .insert_plan(NewPlan {
                name: "solo",
                version: "1.0.0",
                release: 1,
                epoch: 0,
                arch: "x86_64",
            })
            .await
            .unwrap();
        db.insert_part(NewPart {
            name: "solo",
            plan_id,
            ..Default::default()
        })
        .await
        .unwrap();
        db.set_plan_provenance(
            plan_id,
            wright_registry::database::NewPlanProvenance {
                plan_checksum: Some(&checksum),
                source_checksums: &[],
                wright_version: "test",
                isolation: "none",
            },
        )
        .await
        .unwrap();
        drop(db);

        let mut config = GlobalConfig::default();
        config.general.plans_dir = plans_dir;

        let outdated = filter_outdated_targets(&["solo".to_string()], &config, &db_path)
            .await
            .unwrap();
        assert!(outdated.is_empty());
    }

    #[tokio::test]
    async fn install_rejects_outdated_installed_target_and_points_to_upgrade() {
        let temp = tempfile::tempdir().unwrap();
        let plans_dir = temp.path().join("plans");
        let plan_dir = plans_dir.join("optics");
        std::fs::create_dir_all(&plan_dir).unwrap();
        std::fs::write(
            plan_dir.join("plan.toml"),
            r#"
name = "optics"
version = "0.0.81"
release = 1
description = "optics plan"
license = "MIT"
arch = "x86_64"
"#,
        )
        .unwrap();

        let db_path = temp.path().join("wright.db");
        let db = InstalledDb::open(&db_path, None).await.unwrap();
        let plan_id = db
            .insert_plan(NewPlan {
                name: "optics",
                version: "0.0.80",
                release: 1,
                epoch: 0,
                arch: "x86_64",
            })
            .await
            .unwrap();
        db.insert_part(NewPart {
            name: "optics",
            plan_id,
            ..Default::default()
        })
        .await
        .unwrap();
        drop(db);

        let mut config = GlobalConfig::default();
        config.general.plans_dir = plans_dir;
        config.general.parts_dir = temp.path().join("parts");
        let part_store = wright_part::store::LocalPartStore::new();

        let err = super::execute_install(super::InstallRequest {
            targets: vec!["optics".to_string()],
            deps: crate::resolve::DepDomain::ALL,
            rdeps: crate::resolve::DepDomain::empty(),
            match_policies: vec![crate::resolve::MatchPolicy::Missing],
            dep_match_policies: None,
            deps_depth: None,
            rdeps_depth: None,
            force: true,
            clean: true,
            no_cache: false,
            config: &config,
            db_path: &db_path,
            root_dir: temp.path(),
            verbose: 0,
            quiet: true,
            part_store: &part_store,
            build_opts: None,
            run_hooks: false,
            dry_run: true,
            assume_yes: true,
            resolved_build_set: None,
            inhibit_rebuild: false,
            reject_outdated_targets: true,
        })
        .await
        .unwrap_err();

        let msg = err.to_string();
        assert!(msg.contains("optics"), "unexpected error: {msg}");
        assert!(
            msg.contains("wright upgrade optics"),
            "unexpected error: {msg}"
        );
    }

    #[tokio::test]
    async fn upgrade_with_empty_rdeps_skips_link_dependents() {
        let temp = tempfile::tempdir().unwrap();
        let plans_dir = temp.path().join("plans");
        for (name, version, link_dep) in [
            ("optics", "0.0.81", None),
            ("sigil", "1.4.0", Some("optics")),
        ] {
            let dir = plans_dir.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            let link_line = match link_dep {
                Some(dep) => format!("link_deps = [\"{dep}\"]\n"),
                None => String::new(),
            };
            std::fs::write(
                dir.join("plan.toml"),
                format!(
                    r#"
name = "{name}"
version = "{version}"
release = 1
description = "{name} plan"
license = "MIT"
arch = "x86_64"
{link_line}"#
                ),
            )
            .unwrap();
        }

        let db_path = temp.path().join("wright.db");
        let db = InstalledDb::open(&db_path, None).await.unwrap();
        for (name, version) in [("optics", "0.0.80"), ("sigil", "1.4.0")] {
            let plan_id = db
                .insert_plan(NewPlan {
                    name,
                    version,
                    release: 1,
                    epoch: 0,
                    arch: "x86_64",
                })
                .await
                .unwrap();
            db.insert_part(NewPart {
                name,
                plan_id,
                ..Default::default()
            })
            .await
            .unwrap();
        }
        drop(db);

        let mut config = GlobalConfig::default();
        config.general.plans_dir = plans_dir;

        let with_rdeps = crate::resolve::resolve_build_set(
            &config,
            &db_path,
            vec!["optics".to_string()],
            crate::resolve::ResolveOptions {
                deps: crate::resolve::DepDomain::ALL,
                rdeps: crate::resolve::DepDomain::LINK,
                match_policies: vec![crate::resolve::MatchPolicy::Outdated],
                dep_match_policies: Some(vec![crate::resolve::MatchPolicy::Missing]),
                deps_depth: None,
                rdeps_depth: None,
                include_targets: true,
                preserve_targets: true,
            },
        )
        .await
        .unwrap();
        assert_eq!(with_rdeps.names, vec!["optics", "sigil"]);

        let without_rdeps = crate::resolve::resolve_build_set(
            &config,
            &db_path,
            vec!["optics".to_string()],
            crate::resolve::ResolveOptions {
                deps: crate::resolve::DepDomain::ALL,
                rdeps: crate::resolve::DepDomain::empty(),
                match_policies: vec![crate::resolve::MatchPolicy::Outdated],
                dep_match_policies: Some(vec![crate::resolve::MatchPolicy::Missing]),
                deps_depth: None,
                rdeps_depth: None,
                include_targets: true,
                preserve_targets: true,
            },
        )
        .await
        .unwrap();
        assert_eq!(without_rdeps.names, vec!["optics"]);
    }
}
