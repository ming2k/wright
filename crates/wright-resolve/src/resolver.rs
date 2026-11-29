use std::collections::HashSet;
use std::path::PathBuf;

use crate::error::{ResolveError, Result};
use wright_config::GlobalConfig;
use wright_part::store::LocalPartStore;
use wright_plan::discovery::PlanIndex;
use wright_plan::manifest::PlanManifest;

pub fn plan_search_dirs(config: &GlobalConfig) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    dirs.push(config.general.plans_dir.clone());
    for extra_dir in &config.general.extra_plans_dirs {
        dirs.push(extra_dir.clone());
    }

    dirs
}

/// Folio search directories: `<root>/folios` of every plan root, in plan
/// root precedence order (ADR-0067).
pub fn folio_search_dirs(config: &GlobalConfig) -> Vec<PathBuf> {
    wright_plan::repo::folio_dirs(&plan_search_dirs(config))
}

pub fn setup_part_store(config: &GlobalConfig) -> Result<LocalPartStore> {
    let mut store = LocalPartStore::new();
    store.add_search_dir(config.general.parts_dir.clone());
    Ok(store)
}

pub fn resolve_targets(
    targets: &[String],
    index: &PlanIndex,
    plan_dirs: &[PathBuf],
) -> Result<HashSet<PathBuf>> {
    let mut plans_to_build = HashSet::new();

    for target in targets {
        let clean_target = target.trim();
        if clean_target.is_empty() {
            continue;
        }

        if let Some(path) = index.path_for(clean_target)? {
            plans_to_build.insert(path);
        } else {
            let plan_path = PathBuf::from(clean_target);
            let manifest_path = if plan_path.is_file() {
                plan_path
            } else {
                plan_path.join("plan.toml")
            };

            if manifest_path.exists() {
                plans_to_build.insert(manifest_path);
            } else {
                let mut found = false;
                for plans_dir in plan_dirs {
                    let candidate = plans_dir.join(clean_target).join("plan.toml");
                    if candidate.exists() {
                        PlanManifest::from_file(&candidate).map_err(|e| {
                            ResolveError::context(
                                format!("failed to parse plan '{}'", clean_target),
                                e,
                            )
                        })?;
                        plans_to_build.insert(candidate);
                        found = true;
                        break;
                    }
                }
                if !found {
                    return Err(ResolveError::TargetNotFound(format!(
                        "Target not found: {}",
                        clean_target
                    )));
                }
            }
        }
    }

    Ok(plans_to_build)
}
